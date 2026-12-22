//! `minecraft:inventory_changed`：玩家物品栏哪几格变了，就拿那几格去触发。
//!
//! 官方在 `AbstractContainerMenu.broadcastChanges` 里拿每一格和 `lastSlots` 比，不一样就告诉
//! `ServerPlayer` 的 `containerListener`，槽位属于玩家自己的物品栏时触发一次
//! `INVENTORY_CHANGED(物品栏, 变化的那一堆)`。`ServerPlayer.tick` 每刻广播一次，点击、捡起、
//! `/give` 之后马上再广播一次。这里在每刻的进度触发器之前比一次，点击之后再比一次；物品怎么
//! 来的（捡、合成、熔炼、箱子、交易、命令、重生、进服）都从这里走，入口不用各自去报。
//!
//! `minecraft:inventory_changed`: fired with the slots of a player's inventory that changed.
//!
//! Vanilla `AbstractContainerMenu.broadcastChanges` compares every slot with `lastSlots` and
//! tells the `containerListener` of `ServerPlayer`, which fires
//! `INVENTORY_CHANGED(inventory, the changed stack)` when the slot belongs to the player's own
//! inventory. `ServerPlayer.tick` broadcasts every tick; a click, a pickup and `/give` broadcast
//! again at once. Here the comparison runs before the advancement triggers of each tick and
//! after a click. However an item arrived (picked up, crafted, smelted, from a chest, traded, by
//! command, on respawn or on join), it goes through here and no entry point reports it.

use std::collections::HashMap;

use mc_bamboo_advancements::AdvancementTree;
use mc_bamboo_loot::{IntBounds, ItemPredicate};
use mc_bamboo_protocol::item::ItemStack;
use serde_json::Value;

use crate::{
    advancements::{Listener, PlayerAdvancements},
    inbound::PlayerId,
    inventory::{ARMOR_START, Inventory, OFF_HAND},
    region::Region,
};

pub(crate) const INVENTORY_CHANGED: &str = "minecraft:inventory_changed";

/// 菜单槽位里背包和快捷栏那一段，别的菜单也摆着这 36 格。
///
/// The storage and hotbar among the menu slots; other menus show these 36 too.
const STORAGE: std::ops::Range<usize> = 9..OFF_HAND;

/// 上次触发时物品栏的样子，官方的 `lastSlots`。进服和重生时是空的，所以身上每一堆都会触发
/// 一次，和官方新建 `ServerPlayer` 一样。
///
/// The inventory as of the last trigger, vanilla's `lastSlots`. Empty on join and on respawn, so
/// every stack carried triggers once, as with a new vanilla `ServerPlayer`.
#[derive(Debug, Clone, Default)]
pub(crate) struct SeenInventory {
    slots: Vec<ItemStack>,
    menus_opened: i32,
}

impl SeenInventory {
    /// 从上次到现在变了的那几格里现在的物品，按槽位顺序。
    ///
    /// 新打开的菜单 `lastSlots` 全空，`addSlotListener` 当场广播，所以背包里每一堆再触发一次。
    ///
    /// What the slots that changed since the last call hold now, in slot order.
    ///
    /// A newly opened menu starts with empty `lastSlots` and `addSlotListener` broadcasts at
    /// once, so every stack in storage triggers again.
    fn changes(&mut self, inventory: &mut Inventory, menus_opened: i32) -> Vec<ItemStack> {
        let first = self.slots.is_empty();
        let opened = self.menus_opened != menus_opened;
        if !inventory.slots.take_touched() && !opened && !first {
            return Vec::new();
        }
        self.menus_opened = menus_opened;
        if first {
            self.slots = vec![ItemStack::empty(); inventory.slots.len()];
        }
        let mut changed = Vec::new();
        for (slot, (seen, now)) in self
            .slots
            .iter_mut()
            .zip(inventory.slots.iter())
            .enumerate()
            .skip(ARMOR_START)
        {
            let same = *seen == *now || (seen.is_empty() && now.is_empty());
            if same && !(opened && STORAGE.contains(&slot) && !now.is_empty()) {
                continue;
            }
            if !same {
                *seen = now.clone();
            }
            changed.push(now.clone());
        }
        changed
    }
}

/// 官方 `Inventory` 的全部 43 格：36 格物品、盔甲、副手、身体和鞍。
///
/// All 43 slots of vanilla's `Inventory`: 36 items, armour, off hand, body and saddle.
fn contents(inventory: &Inventory) -> impl Iterator<Item = &ItemStack> {
    inventory.slots[ARMOR_START..]
        .iter()
        .chain([&inventory.body, &inventory.saddle])
}

/// `InventoryChangeTrigger.trigger` 数的三样：满的、空的、有东西的格子数。
///
/// What `InventoryChangeTrigger.trigger` counts: full, empty and occupied slots.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct SlotCounts {
    full: i32,
    empty: i32,
    occupied: i32,
}

impl SlotCounts {
    fn of<'a>(stacks: impl Iterator<Item = &'a ItemStack>) -> Self {
        let mut counts = Self::default();
        for stack in stacks {
            if stack.is_empty() {
                counts.empty += 1;
                continue;
            }
            counts.occupied += 1;
            if stack.count >= stack.max_stack_size() {
                counts.full += 1;
            }
        }
        counts
    }
}

/// 一条 `inventory_changed` 判据的条件，`InventoryChangeTrigger$TriggerInstance`。
///
/// The conditions of one `inventory_changed` criterion,
/// `InventoryChangeTrigger$TriggerInstance`.
#[derive(Debug)]
struct Conditions {
    /// `full`、`empty`、`occupied`。没写 `slots` 是 `None`。
    ///
    /// `full`, `empty` and `occupied`; `None` without `slots`.
    slots: Option<[IntBounds; 3]>,
    items: Vec<ItemPredicate>,
}

impl Conditions {
    /// 解析不了的是 `None`：官方那样的进度根本加载不出来，这里一律不匹配。
    ///
    /// `None` when it does not parse: vanilla would not load such an advancement, here it never
    /// matches.
    fn parse(conditions: &Value) -> Option<Self> {
        let bounds = |slots: &Value, key: &str| match slots.get(key) {
            Some(value) => IntBounds::parse(value, key).ok(),
            None => Some(IntBounds::ANY),
        };
        let slots = match conditions.get("slots") {
            Some(slots) => Some([
                bounds(slots, "full")?,
                bounds(slots, "empty")?,
                bounds(slots, "occupied")?,
            ]),
            None => None,
        };
        let items = match conditions.get("items") {
            Some(items) => items
                .as_array()?
                .iter()
                .map(|item| ItemPredicate::parse(item, "advancement").ok())
                .collect::<Option<_>>()?,
            None => Vec::new(),
        };
        Some(Self { slots, items })
    }

    /// 官方 `TriggerInstance.matches`：先比格子数；没有物品谓词就算过；只有一条时只看变化的
    /// 那一堆；有几条时物品栏里每条都要有东西满足。
    ///
    /// Vanilla `TriggerInstance.matches`: the slot counts first; no item predicate passes; a
    /// single one looks only at the changed stack; with several, something in the inventory has to
    /// satisfy each.
    fn match_change(
        &self,
        changed: &ItemStack,
        counts: impl FnOnce() -> SlotCounts,
        inventory: &[&ItemStack],
    ) -> bool {
        if let Some([full, empty, occupied]) = &self.slots {
            let counts = counts();
            if !(full.matches(counts.full)
                && empty.matches(counts.empty)
                && occupied.matches(counts.occupied))
            {
                return false;
            }
        }
        match self.items.as_slice() {
            [] => true,
            [only] => satisfies(only, changed),
            several => several
                .iter()
                .all(|item| inventory.iter().any(|stack| satisfies(item, stack))),
        }
    }
}

/// `ItemPredicate.test`，空堆不算。没写组件条件的（几乎全部）不用换成战利品物品堆。
///
/// `ItemPredicate.test`, never for an empty stack. Without component conditions, which is almost
/// always, the stack need not become a loot stack.
fn satisfies(predicate: &ItemPredicate, stack: &ItemStack) -> bool {
    if stack.is_empty() {
        return false;
    }
    if predicate.components.is_empty() {
        return predicate
            .items
            .as_ref()
            .is_none_or(|items| items.contains(&stack.item))
            && predicate.count.matches(stack.count);
    }
    predicate
        .matches(&crate::loot_stacks::from_item(stack))
        .unwrap_or(false)
}

#[derive(Debug)]
struct InventoryCriterion {
    listener: Listener,
    conditions: Conditions,
}

/// 一棵进度树的全部 `inventory_changed` 判据，按变化的那一堆是什么物品分好。
///
/// 内置进度里有一千九百多条，绝大多数只认一两种物品；捡起一样东西只看写着它的那几条。标签在
/// 编译时展开：带着自己标签的数据包总有自己的进度树。
///
/// All `inventory_changed` criteria of one advancement tree, sorted by the item of the changed
/// stack.
///
/// The built-in advancements have over nineteen hundred and nearly all name one or two items, so
/// picking something up looks only at the few naming it. Tags are expanded when compiling: a data
/// pack with its own tags always has its own tree.
#[derive(Debug, Default)]
pub(crate) struct InventoryCriteria {
    all: Vec<InventoryCriterion>,
    /// 只有一条物品谓词、写了物品的：物品 → `all` 的下标。
    ///
    /// A single item predicate naming items: item → indices into `all`.
    by_item: HashMap<i32, Vec<u32>>,
    /// 只有一条物品谓词、没写物品的（只看数量或组件）。
    ///
    /// A single item predicate naming no item (only a count or components).
    any_item: Vec<u32>,
    /// 看整个物品栏的：没有物品谓词，或者有好几条。哪一格变了结果都一样，一次只判一遍。
    ///
    /// About the whole inventory: no item predicate or several. The result does not depend on
    /// which slot changed, so they are judged once.
    whole: Vec<u32>,
}

impl InventoryCriteria {
    pub(crate) fn compile(tree: &AdvancementTree) -> Self {
        let mut criteria = Self::default();
        for (index, node) in tree.nodes.iter().enumerate() {
            for (position, (_, criterion)) in node.advancement.criteria.iter().enumerate() {
                if criterion.trigger == INVENTORY_CHANGED
                    && let Some(conditions) = Conditions::parse(&criterion.conditions)
                {
                    criteria.add(Listener::new(index, position), conditions);
                }
            }
        }
        criteria
    }

    fn add(&mut self, listener: Listener, conditions: Conditions) {
        let at = self.all.len() as u32;
        match conditions.items.as_slice() {
            [only] => match &only.items {
                Some(items) => {
                    for &item in items {
                        let criteria = self.by_item.entry(item).or_default();
                        if criteria.last() != Some(&at) {
                            criteria.push(at);
                        }
                    }
                }
                None => self.any_item.push(at),
            },
            _ => self.whole.push(at),
        }
        self.all.push(InventoryCriterion {
            listener,
            conditions,
        });
    }

    /// 这几堆变化满足了哪些还在听的判据。`player` 谓词由调用方接着判。
    ///
    /// The criteria still listened to that these changes satisfy. The caller goes on to judge the
    /// `player` predicate.
    fn matching(
        &self,
        tree: &AdvancementTree,
        advancements: &PlayerAdvancements,
        inventory: &Inventory,
        changed: &[ItemStack],
    ) -> Vec<Listener> {
        let mut counts = None;
        let stacks: Vec<&ItemStack> = if self.whole.is_empty() {
            Vec::new()
        } else {
            contents(inventory)
                .filter(|stack| !stack.is_empty())
                .collect()
        };
        let mut matched = Vec::new();
        let mut judge = |at: u32, stack: &ItemStack| {
            let criterion = &self.all[at as usize];
            if advancements.listens_to(tree, criterion.listener)
                && criterion.conditions.match_change(
                    stack,
                    || *counts.get_or_insert_with(|| SlotCounts::of(contents(inventory))),
                    &stacks,
                )
            {
                matched.push(criterion.listener);
            }
        };
        for stack in changed.iter().filter(|stack| !stack.is_empty()) {
            let named = self.by_item.get(&stack.item).map_or(&[][..], Vec::as_slice);
            for &at in named.iter().chain(&self.any_item) {
                judge(at, stack);
            }
        }
        for &at in &self.whole {
            judge(at, &changed[0]);
        }
        matched
    }
}

/// 官方 `broadcastChanges` 里触发 `INVENTORY_CHANGED` 的那一半：物品栏自上次以来没动过时只看
/// 两个数就返回。
///
/// The half of vanilla `broadcastChanges` that fires `INVENTORY_CHANGED`. With the inventory
/// untouched since the last call it returns after looking at two numbers.
pub(crate) fn broadcast(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let changed = player
        .trigger_tracking
        .inventory
        .changes(&mut player.inventory, player.container_counter);
    if changed.is_empty() {
        return;
    }
    crate::advancements::catch_up(region, id);
    let data = region.global.data.clone();
    let source = &data.advancements;
    let tree = source.tree();
    let player = &region.players[&id];
    let matched = source.conditions().inventory().matching(
        tree,
        &player.advancements,
        &player.inventory,
        &changed,
    );
    if matched.is_empty() {
        return;
    }
    data.loot
        .scope(|| crate::advancement_triggers::award_matched(region, id, source, matched));
}

/// 对拍用：物品栏里是 `stacks`（`{"id", "count"}` 或名字），第 `changed` 堆刚变。
///
/// For the oracle: the inventory holds `stacks` (`{"id", "count"}` or a name) and the one at
/// `changed` just changed.
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) fn matches_event(conditions: &Value, payload: &Value) -> bool {
    let Some(conditions) = Conditions::parse(conditions) else {
        return false;
    };
    let stacks: Vec<ItemStack> = payload
        .get("items")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|stack| {
            let (id, count) = match stack {
                Value::String(id) => (id.as_str(), 1),
                stack => (
                    stack.get("id")?.as_str()?,
                    stack.get("count").and_then(Value::as_i64).unwrap_or(1) as i32,
                ),
            };
            Some(ItemStack::new(mc_bamboo_data::item_id_by_name(id)?, count))
        })
        .collect();
    let changed = payload.get("changed").and_then(Value::as_u64).unwrap_or(0) as usize;
    let Some(changed) = stacks.get(changed) else {
        return false;
    };
    let mut inventory = Inventory::default();
    for (slot, stack) in inventory.slots[STORAGE].iter_mut().zip(&stacks) {
        *slot = stack.clone();
    }
    let held: Vec<&ItemStack> = contents(&inventory).collect();
    conditions.match_change(changed, || SlotCounts::of(contents(&inventory)), &held)
}

#[cfg(test)]
mod tests;
