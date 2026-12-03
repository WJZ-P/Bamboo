//! `/execute if|unless items|slots` 和实体子谓词 `minecraft:slots` 共用的槽位视图。
//!
//! 官方 `ExecuteCommand.countItems` / `countSlots` 把一个 `SlotSource` 交给
//! `ItemAccessor`，由实体或方块实体的 `SlotProvider.getSlot(int)` 取出非空槽，
//! 再数个数或把命中物品谓词的物品数量加起来。`SlotsPredicate.matches` 同样按
//! `SlotProvider.getSlot` 逐格问。这里用「槽位编号 → 物品」的映射表达这个视图：
//! 在表里＝`getSlot` 返回非 null（物品可以是空的），不在表里＝返回 null、跳过。
//!
//! The game's slot view shared by `/execute if|unless items|slots` and the
//! `minecraft:slots` entity sub-predicate. Official `countItems`/`countSlots` hand a
//! `SlotSource` to an `ItemAccessor`, whose `SlotProvider.getSlot(int)` yields the
//! non-null slots; `SlotsPredicate.matches` queries the same provider per slot. Here
//! a `slot id -> stack` map models it: present means `getSlot` returned non-null
//! (the stack may be empty), absent means it returned null and is skipped.

use std::collections::BTreeMap;

use mc_bamboo_blocks::entity::{
    EntityKind, KindPublic, KindState,
    decor::DecorKind,
    mob::pillager::Pillager,
    mob::{Mob, MobType, villager::VillagerInventory},
};
use mc_bamboo_command::ItemPredicateInput;
use mc_bamboo_core::BlockPos;
use mc_bamboo_loot::LootStack;
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_protocol::packet::play::EquipmentSlot as WireSlot;

use crate::{
    command::{
        feedback::{CommandFail, fail_with},
        select::Target,
    },
    container::{self, ContainerKind},
    interaction::level::game_stack_to_loot,
    inventory::menu_slot,
    region::Region,
};

/// `LivingEntity.getEquipmentSlot` 认得的八个装备槽编号；生物 / 玩家都有这些槽。
///
/// The eight equipment slot ids recognised by `LivingEntity.getEquipmentSlot`;
/// both mobs and players expose them.
const EQUIPMENT_IDS: [i32; 8] = [98, 99, 100, 101, 102, 103, 105, 106];

/// `EquipmentSlot` 到 `SlotProvider` 的槽位编号，和 `SlotRanges` 的装备项一致。
///
/// Map `EquipmentSlot` to its `SlotProvider` id, as used by `SlotRanges`.
fn slot_id(slot: WireSlot) -> i32 {
    match slot {
        WireSlot::MainHand => 98,
        WireSlot::OffHand => 99,
        WireSlot::Feet => 100,
        WireSlot::Legs => 101,
        WireSlot::Chest => 102,
        WireSlot::Head => 103,
        WireSlot::Body => 105,
        WireSlot::Saddle => 106,
    }
}

/// `countSlots`：`getSlotsFromRange` 之后 `SlotCollection.size()`，即范围内存在的槽数。
///
/// `countSlots`: `SlotCollection.size()` after `getSlotsFromRange`, i.e. the number
/// of existing slots in the range.
pub fn count_slots(slots: &BTreeMap<i32, LootStack>, ids: &[i32]) -> i32 {
    ids.iter().filter(|id| slots.contains_key(id)).count() as i32
}

/// `countItems`：范围内存在的槽里，命中 `ItemPredicateArgument` 的物品数量之和。
///
/// `countItems`: sum of `ItemStack.getCount()` over the existing slots in the range
/// whose stack matches the `ItemPredicateArgument`.
pub fn count_items(
    slots: &BTreeMap<i32, LootStack>,
    ids: &[i32],
    predicate: &ItemPredicateInput,
) -> i32 {
    ids.iter()
        .filter_map(|id| slots.get(id))
        .filter(|stack| item_matches(predicate, stack))
        .map(|stack| stack.count)
        .fold(0, i32::wrapping_add)
}

/// `ItemPredicateArgument` 的基本类型检查：通配符、物品或物品标签。
///
/// Basic `ItemPredicateArgument` type check: wildcard, item or item tag.
fn item_matches(predicate: &ItemPredicateInput, stack: &LootStack) -> bool {
    match predicate {
        ItemPredicateInput::Any => true,
        ItemPredicateInput::Item(expected) => mc_bamboo_data::items::ITEMS
            .iter()
            .position(|item| item.name == expected.name)
            .is_some_and(|id| id as i32 == stack.item),
        ItemPredicateInput::Tag { item_ids, .. } => item_ids.contains(&stack.item),
    }
}

/// 一个命令目标的 `SlotProvider` 视图（战利品形式，给谓词和 `/execute if items`）。
///
/// The `SlotProvider` view of one command target, as loot stacks (for predicates and
/// `/execute if items`).
pub fn entity_slots(region: &Region, target: Target) -> BTreeMap<i32, LootStack> {
    entity_items(region, target)
        .iter()
        .map(|(id, stack)| (*id, game_stack_to_loot(stack)))
        .collect()
}

/// 一个命令目标的 `SlotProvider` 视图：在表里＝`getSlot` 非 null，值是槽里的物品原样。
///
/// The `SlotProvider` view of one command target: present means `getSlot` is non-null;
/// the value is the slot's item as it is.
pub(crate) fn entity_items(region: &Region, target: Target) -> BTreeMap<i32, ItemStack> {
    match target {
        Target::Player(id) => player_items(region, id),
        Target::World(uid) => world_items(region, uid),
    }
}

/// `BlockItemAccessor.getContainer` 只读指定方块实体；双箱不合并。
///
/// `BlockItemAccessor.getContainer` reads only the addressed block entity, not a merged chest.
pub(super) fn block_slots(
    region: &mut Region,
    pos: BlockPos,
    ids: &[i32],
    read_items: bool,
) -> Result<BTreeMap<i32, LootStack>, CommandFail> {
    Ok(
        block_items(region, pos, ids, read_items, BlockRole::Source)?
            .iter()
            .map(|(id, stack)| (*id, game_stack_to_loot(stack)))
            .collect(),
    )
}

/// 方块在 `/item` 里是来源还是目标：认不出容器时报的键不同。
///
/// Whether a block is the source or the target in `/item`: the "not a container" key
/// differs.
#[derive(Clone, Copy)]
pub(crate) enum BlockRole {
    Source,
    Target,
}

/// [`block_slots`] 的物品原样版：`ids` 里存在的槽（不去重）和物品。`read_items` 为假时不碰
/// 物品，也就不解包战利品表（`countSlots` 只数槽）。
///
/// The as-is item version of [`block_slots`]: the existing slots of `ids` (duplicates
/// kept) and their items. With `read_items` false the items are not touched, so the loot
/// table stays packed (`countSlots` only counts slots).
pub(crate) fn block_items(
    region: &mut Region,
    pos: BlockPos,
    ids: &[i32],
    read_items: bool,
    role: BlockRole,
) -> Result<BTreeMap<i32, ItemStack>, CommandFail> {
    let kind = container_at(region, pos, role)?;
    let slots = ids
        .iter()
        .copied()
        .filter(|&id| (0..kind.slots() as i32).contains(&id));
    if read_items && slots.clone().next().is_some() {
        crate::container_loot::unpack_at(region, pos);
    }
    let entry = region.containers.get(&pos);
    Ok(slots
        .map(|id| {
            let stack = if read_items {
                entry
                    .and_then(|entry| entry.slots.get(id as usize))
                    .cloned()
                    .unwrap_or_else(ItemStack::empty)
            } else {
                ItemStack::empty()
            };
            (id, stack)
        })
        .collect())
}

/// `BlockItemAccessor.getContainer`：这一格的方块实体得是 `Container`（末影箱不是）。
///
/// `BlockItemAccessor.getContainer`: the block entity here must be a `Container` (an
/// ender chest is not).
pub(crate) fn container_at(
    region: &Region,
    pos: BlockPos,
    role: BlockRole,
) -> Result<ContainerKind, CommandFail> {
    container::kind_in(&region.chunks, pos)
        .filter(|&kind| kind != ContainerKind::EnderChest)
        .ok_or_else(|| {
            let key = match role {
                BlockRole::Source => "commands.item.source.not_a_container",
                BlockRole::Target => "commands.item.target.not_a_container",
            };
            fail_with(key, [pos.x.into(), pos.y.into(), pos.z.into()])
        })
}

/// `Player.getSlot` 的覆盖：背包、末影箱、合成、光标和装备槽。
///
/// The `Player.getSlot` overrides: inventory, ender chest, crafting, cursor and
/// equipment slots.
fn player_items(region: &Region, id: crate::inbound::PlayerId) -> BTreeMap<i32, ItemStack> {
    let Some(player) = region.players.get(&id) else {
        return BTreeMap::new();
    };
    let inv = &player.inventory;
    let mut out = BTreeMap::new();
    // `Inventory.items` 的 36 格，`menu_slot` 换算成菜单下标。
    // The 36 `Inventory.items` slots, mapped through `menu_slot`.
    for slot in 0..36 {
        out.insert(slot as i32, inv.slots[menu_slot(slot)].clone());
    }
    for slot in crate::entity_sync::EQUIPMENT_SLOTS {
        if let Some(stack) = inv.equipment(slot) {
            out.insert(slot_id(slot), stack.clone());
        }
    }
    for (index, stack) in player.ender_chest.slots.iter().take(27).enumerate() {
        out.insert(200 + index as i32, stack.clone());
    }
    let carried = region.menus.get(&id).map_or_else(
        || player.inventory_cursor.carried(),
        crate::menu::Menu::carried,
    );
    out.insert(499, carried.clone());
    // `InventoryMenu.getCraftSlots()`：菜单槽 1..4。
    // `InventoryMenu.getCraftSlots()`: menu slots 1..4.
    for index in 0..4 {
        out.insert(500 + index, inv.slots[1 + index as usize].clone());
    }
    out
}

/// 世界实体的 `SlotProvider`：装备槽以及已建模的实体容器覆盖。
///
/// World entity `SlotProvider`: equipment slots and modeled entity container overrides.
fn world_items(region: &Region, uid: i32) -> BTreeMap<i32, ItemStack> {
    let Some(row) = region
        .entities
        .row_of(uid)
        .and_then(|i| region.entities.row_at(i))
    else {
        return BTreeMap::new();
    };
    match (&row.public.kind, &row.state.kind) {
        (KindPublic::Mob(public), KindState::Mob(mob)) => {
            let mut out = EQUIPMENT_IDS
                .into_iter()
                .map(|id| (id, ItemStack::empty()))
                .collect::<BTreeMap<_, _>>();
            out.extend(
                public
                    .equipment
                    .iter()
                    .map(|(slot, stack)| (slot_id(*slot), stack.clone())),
            );
            if mob.mob_type == MobType::Pillager {
                out.extend((0..Pillager::SIZE).map(|i| {
                    (
                        300 + i as i32,
                        mob.pillager.item(i).cloned().unwrap_or_default(),
                    )
                }));
            }
            if let Some(inventory) = mob_inventory(mob) {
                out.extend(
                    (0..VillagerInventory::SIZE)
                        .map(|index| (300 + index as i32, inventory.get(index))),
                );
            }
            if let Some(equine) = &mob.equine {
                if is_chested_equine(mob.mob_type) {
                    let chest = if equine.chested {
                        ItemStack::new(mc_bamboo_data::items::CHEST, 1)
                    } else {
                        ItemStack::empty()
                    };
                    out.insert(499, chest);
                }
                out.extend(
                    equine
                        .chest_items
                        .iter()
                        .enumerate()
                        .map(|(index, stack)| (500 + index as i32, stack.clone())),
                );
            }
            out
        }
        (KindPublic::Item { stack, .. }, _) => single_stack(stack),
        (KindPublic::ItemFrame(frame), _) => single_stack(&frame.item),
        (KindPublic::SmallFireball(ball) | KindPublic::LargeFireball(ball), _) => {
            single_stack(&ball.item)
        }
        (KindPublic::Decor(decor), _) => match &decor.kind {
            DecorKind::Item { stack, .. } => single_stack(stack),
            _ => BTreeMap::new(),
        },
        (_, KindState::Arrow(arrow)) => single_stack(&arrow.pickup_item),
        (_, KindState::Boat(boat)) => boat
            .chest
            .as_ref()
            .map_or_else(BTreeMap::new, |chest| indexed(&chest.items)),
        (_, KindState::Minecart(cart)) => indexed(&cart.items),
        _ => BTreeMap::new(),
    }
}

fn mob_inventory(mob: &Mob) -> Option<&VillagerInventory> {
    match mob.mob_type {
        MobType::Villager | MobType::WanderingTrader => Some(&mob.villager.inventory),
        MobType::Piglin => Some(&mob.piglin.inventory),
        _ => None,
    }
}

fn mob_inventory_mut(mob: &mut Mob) -> Option<&mut VillagerInventory> {
    match mob.mob_type {
        MobType::Villager | MobType::WanderingTrader => Some(&mut mob.villager.inventory),
        MobType::Piglin => Some(&mut mob.piglin.inventory),
        _ => None,
    }
}

/// `AbstractChestedHorse`：驴、骡、羊驼和行商羊驼，499 号是箱子。
///
/// `AbstractChestedHorse`: donkeys, mules, llamas and trader llamas; slot 499 is the chest.
fn is_chested_equine(kind: MobType) -> bool {
    matches!(
        kind,
        MobType::Donkey | MobType::Mule | MobType::Llama | MobType::TraderLlama
    )
}

fn single_stack(stack: &ItemStack) -> BTreeMap<i32, ItemStack> {
    BTreeMap::from([(0, stack.clone())])
}

fn indexed(items: &[ItemStack]) -> BTreeMap<i32, ItemStack> {
    items
        .iter()
        .enumerate()
        .map(|(id, stack)| (id as i32, stack.clone()))
        .collect()
}

/// `Container.getMaxStackSize(stack)`：容器上限 99 和物品自己的上限取小，`SimpleContainer`
/// 和方块容器的 `setItem` 都按它 `limitSize`。
///
/// `Container.getMaxStackSize(stack)`: the smaller of the container's 99 and the item's
/// own limit; `SimpleContainer` and block containers `limitSize` to it in `setItem`.
fn limited(mut stack: ItemStack) -> ItemStack {
    let limit = stack.max_stack_size().min(99);
    if stack.count > limit {
        stack.count = limit;
    }
    stack
}

/// `SlotAccess.set` 落在一个命令目标上：返回官方 `set` 的布尔值（装备槽的物品不合适时为假）。
/// 玩家的物品栏改了就照官方 `broadcastChanges` 同步给这名玩家。
///
/// `SlotAccess.set` on one command target, returning the official `set` boolean (false
/// when an equipment slot rejects the item). A changed player inventory is synced to that
/// player as vanilla `broadcastChanges` does.
pub(crate) fn set_entity_slot(
    region: &mut Region,
    target: Target,
    id: i32,
    stack: ItemStack,
) -> bool {
    match target {
        Target::Player(player) => set_player_slot(region, player, id, stack),
        Target::World(uid) => set_world_slot(region, uid, id, stack),
    }
}

/// 一个协议装备槽的 `SlotAccess.set` 校验（`LivingEntity.createEquipmentSlotAccess`）：主手、
/// 副手和头直接放；别的槽要么放空，要么 `getEquipmentSlotForItem` 正好是这一格。
/// `can_use` 是 `canUseSlot`，它不认的槽 `getEquipmentSlotForItem` 退回主手。
///
/// The `SlotAccess.set` check of one equipment slot (`LivingEntity.createEquipmentSlotAccess`):
/// main hand, off hand and head take anything; other slots take an empty stack or one whose
/// `getEquipmentSlotForItem` is exactly this slot. `can_use` is `canUseSlot`; a slot it
/// rejects makes `getEquipmentSlotForItem` fall back to the main hand.
fn equipment_accepts(
    slot: WireSlot,
    stack: &ItemStack,
    can_use: impl Fn(WireSlot) -> bool,
) -> bool {
    if matches!(
        slot,
        WireSlot::MainHand | WireSlot::OffHand | WireSlot::Head
    ) || stack.is_empty()
    {
        return true;
    }
    let wanted = wire_slot_of_registry(mc_bamboo_recipes::equipment_slot_for_item(stack));
    let wanted = if can_use(wanted) {
        wanted
    } else {
        WireSlot::MainHand
    };
    wanted == slot
}

/// `minecraft:equipment_slot` 注册表 ID → 协议装备槽。
///
/// `minecraft:equipment_slot` registry id → protocol equipment slot.
const fn wire_slot_of_registry(id: i32) -> WireSlot {
    match id {
        1 => WireSlot::Feet,
        2 => WireSlot::Legs,
        3 => WireSlot::Chest,
        4 => WireSlot::Head,
        5 => WireSlot::OffHand,
        6 => WireSlot::Body,
        7 => WireSlot::Saddle,
        _ => WireSlot::MainHand,
    }
}

/// `LivingEntity.getEquipmentSlot(int)` 的反查。
///
/// The inverse of `LivingEntity.getEquipmentSlot(int)`.
const fn equipment_slot_of_id(id: i32) -> Option<WireSlot> {
    Some(match id {
        98 => WireSlot::MainHand,
        99 => WireSlot::OffHand,
        100 => WireSlot::Feet,
        101 => WireSlot::Legs,
        102 => WireSlot::Chest,
        103 => WireSlot::Head,
        105 => WireSlot::Body,
        106 => WireSlot::Saddle,
        _ => return None,
    })
}

fn set_player_slot(
    region: &mut Region,
    player_id: crate::inbound::PlayerId,
    id: i32,
    stack: ItemStack,
) -> bool {
    let Region {
        players,
        links,
        menus,
        ..
    } = region;
    let Some(player) = players.get_mut(&player_id) else {
        return false;
    };
    let menu_index = match id {
        // `Inventory.setItem`：不截数量。
        // `Inventory.setItem`: no count limit.
        0..36 => menu_slot(id as usize),
        200..227 => {
            // `PlayerEnderChestContainer` 是 `SimpleContainer`：截到上限。开着末影箱菜单时
            // 菜单的 tick 会把变化发出去。
            // `PlayerEnderChestContainer` is a `SimpleContainer`: limited. An open ender
            // chest menu sends the change from its tick.
            let Some(slot) = player.ender_chest.slots.get_mut((id - 200) as usize) else {
                return false;
            };
            *slot = limited(stack);
            return true;
        }
        499 => {
            // `containerMenu.setCarried`。
            match menus.get_mut(&player_id) {
                Some(menu) => menu.set_carried(stack),
                None => crate::menu::station::set_inventory_carried(player, links, stack),
            }
            return true;
        }
        500..504 => {
            return crate::menu::station::set_crafting_input(
                region,
                player_id,
                1 + (id - 500) as usize,
                stack,
            );
        }
        _ => {
            let Some(slot) = equipment_slot_of_id(id) else {
                return false;
            };
            // 玩家的 `canUseSlot` 恒真。
            // A player's `canUseSlot` is always true.
            if !equipment_accepts(slot, &stack, |_| true) {
                return false;
            }
            match player.inventory.equipment_index(slot) {
                Some(index) => index,
                None => {
                    let Some(worn) = player.inventory.equipment_mut(slot) else {
                        return false;
                    };
                    *worn = stack;
                    return true;
                }
            }
        }
    };
    player.inventory.slots[menu_index] = stack;
    // 官方 `containerMenu.broadcastChanges()`：没开别的菜单时马上发这一格；开着的菜单由它
    // 自己的 tick 发，物品栏菜单独有的格子等菜单关了再发。
    // Vanilla `containerMenu.broadcastChanges()`: with no other menu open the slot goes out
    // at once; an open menu sends from its own tick, and slots only the inventory menu has
    // wait until it closes.
    crate::menu::station::mark_inventory_slot(player, menu_index);
    if !menus.contains_key(&player_id) {
        crate::inventory::send_slot(player, links, menu_index);
    }
    true
}

fn set_world_slot(region: &mut Region, uid: i32, id: i32, stack: ItemStack) -> bool {
    region
        .entities
        .with_mut(uid, |entity| match &mut entity.kind {
            EntityKind::Mob(mob) => set_mob_slot(mob, id, stack),
            EntityKind::Item(item) if id == 0 => {
                item.stack = stack;
                true
            }
            EntityKind::ItemFrame(frame) if id == 0 => {
                // `ItemFrame.setItem`：只留一个。
                // `ItemFrame.setItem`: keeps a single item.
                let mut stack = stack;
                if !stack.is_empty() {
                    stack.count = 1;
                }
                frame.item = stack;
                true
            }
            EntityKind::SmallFireball(ball) if id == 0 => {
                ball.item = mc_bamboo_blocks::entity::small_fireball::item_copy(&stack);
                true
            }
            EntityKind::LargeFireball(ball) if id == 0 => {
                ball.core.item = mc_bamboo_blocks::entity::small_fireball::item_copy(&stack);
                true
            }
            EntityKind::Decor(decor) if id == 0 => {
                if let DecorKind::Item { stack: item, .. } =
                    &mut std::sync::Arc::make_mut(decor).kind
                {
                    *item = stack;
                    true
                } else {
                    false
                }
            }
            EntityKind::Arrow(arrow) if id == 0 => {
                arrow.pickup_item = stack;
                true
            }
            // `ContainerEntity.getChestVehicleSlot`：`setChestVehicleItem` 截到上限。
            // `ContainerEntity.getChestVehicleSlot`: `setChestVehicleItem` limits the count.
            EntityKind::Minecart(cart) => match cart.items.get_mut(id as usize) {
                Some(slot) if id >= 0 => {
                    *slot = limited(stack);
                    true
                }
                _ => false,
            },
            EntityKind::Boat(boat) => match boat
                .chest
                .as_mut()
                .and_then(|chest| chest.items.get_mut(usize::try_from(id).ok()?))
            {
                Some(slot) => {
                    *slot = limited(stack);
                    true
                }
                None => false,
            },
            _ => false,
        })
        .unwrap_or(false)
}

fn set_mob_slot(mob: &mut Mob, id: i32, stack: ItemStack) -> bool {
    if let Some(slot) = equipment_slot_of_id(id) {
        if !equipment_accepts(slot, &stack, |slot| can_use_slot(mob, slot)) {
            return false;
        }
        mob.equipment.set(slot, stack);
        return true;
    }
    if mob.mob_type == MobType::Pillager && (300..300 + Pillager::SIZE as i32).contains(&id) {
        return mob.pillager.set_item((id - 300) as usize, stack);
    }
    if (300..300 + VillagerInventory::SIZE as i32).contains(&id)
        && let Some(inventory) = mob_inventory_mut(mob)
    {
        inventory.set((id - 300) as usize, limited(stack));
        return true;
    }
    let kind = mob.mob_type;
    let Some(equine) = mob.equine.as_mut() else {
        return false;
    };
    if id == 499 && is_chested_equine(kind) {
        // `AbstractChestedHorse` 的 499 号：放空摘箱子，放箱子装箱子，别的放不进；装卸时
        // `createInventory` 按新大小重建背包，多出来的物品丢掉。
        // `AbstractChestedHorse` slot 499: empty removes the chest, a chest adds one,
        // anything else is refused; `createInventory` rebuilds the inventory at the new
        // size and drops whatever no longer fits.
        let chested = if stack.is_empty() {
            false
        } else if stack.item == mc_bamboo_data::items::CHEST {
            true
        } else {
            return false;
        };
        if equine.chested != chested {
            equine.chested = chested;
            let size = if chested {
                mc_bamboo_blocks::entity::mob::equine::chest_size(kind, equine.strength)
            } else {
                0
            };
            equine.chest_items.resize(size, ItemStack::empty());
        }
        return true;
    }
    match usize::try_from(id - 500)
        .ok()
        .and_then(|index| equine.chest_items.get_mut(index))
    {
        Some(slot) => {
            *slot = limited(stack);
            true
        }
        None => false,
    }
}

/// 方块容器的 `Container.setItem`（`RandomizableContainerBlockEntity` /
/// `BaseContainerBlockEntity`）：先解包战利品表，放进去，截到上限，再 `setChanged`。
/// 调用方先用 [`block_items`] 确认过这一格存在。
///
/// A block container's `Container.setItem` (`RandomizableContainerBlockEntity` /
/// `BaseContainerBlockEntity`): unpack the loot table, store, limit the count, then
/// `setChanged`. The caller has checked the slot exists through [`block_items`].
pub(crate) fn set_block_slot(
    region: &mut Region,
    pos: BlockPos,
    id: i32,
    stack: ItemStack,
    check_placement: bool,
) -> bool {
    let Some(kind) = container::kind_in(&region.chunks, pos) else {
        return false;
    };
    let Ok(slot) = usize::try_from(id) else {
        return false;
    };
    if slot >= kind.slots() {
        return false;
    }
    crate::container_loot::unpack_at(region, pos);
    if matches!(
        kind,
        ContainerKind::ChiseledBookshelf
            | ContainerKind::Jukebox
            | ContainerKind::DecoratedPot
            | ContainerKind::Shelf
            | ContainerKind::Crafter
    ) {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        let written = world.set_special_container_item(pos, slot, stack, check_placement);
        let effects = world.into_effects();
        crate::interaction::send_effects(region, None, &effects);
        if written {
            region.dirty.mark(pos.chunk());
            if kind == ContainerKind::Shelf {
                crate::block_items::refresh_update_tag(region, pos);
                region.block_changes.changed.push(pos);
            }
        }
        return written;
    }
    let entry = container::entry_at(region, pos, kind);
    entry.slots[slot] = limited(stack);
    crate::region::block_entity_cell::set_changed(region, pos);
    true
}

/// `LivingEntity.canUseSlot` 和它的覆盖（盔甲架、猪、炽足兽、马类）。
///
/// `LivingEntity.canUseSlot` and its overrides (armour stand, pig, strider, horses).
fn can_use_slot(mob: &Mob, slot: WireSlot) -> bool {
    let grown_alive = mob.health > 0.0 && !mob.is_baby();
    match mob.mob_type {
        MobType::ArmorStand => {
            !matches!(slot, WireSlot::Body | WireSlot::Saddle)
                && !mob.armor_stand.is_disabled(
                    slot as i32,
                    matches!(slot, WireSlot::MainHand | WireSlot::OffHand),
                )
        }
        MobType::Pig | MobType::Strider if slot == WireSlot::Saddle => grown_alive,
        MobType::HappyGhast | MobType::SulfurCube if slot == WireSlot::Body => grown_alive,
        // `AbstractNautilus.canUseSlot`：鞍和身体要活着、成年、驯服。
        // `AbstractNautilus.canUseSlot`: saddle and body need alive, grown and tame.
        MobType::Nautilus | MobType::ZombieNautilus
            if matches!(slot, WireSlot::Saddle | WireSlot::Body) =>
        {
            grown_alive && mob.tame.is_tame()
        }
        // `AbstractHorse.canUseSlot`：鞍要活着、成年、驯服；马、骷髅马、僵尸马和两种羊驼覆盖成恒真。
        // `AbstractHorse.canUseSlot`: a saddle needs alive, grown and tame; horses,
        // skeleton and zombie horses and both llamas override it to always true.
        MobType::Donkey | MobType::Mule | MobType::Camel | MobType::CamelHusk
            if slot == WireSlot::Saddle =>
        {
            grown_alive && mob.equine.as_ref().is_some_and(|equine| equine.tame)
        }
        _ => true,
    }
}
