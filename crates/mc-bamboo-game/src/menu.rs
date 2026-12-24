//! 容器菜单：打开、点击、同步和关闭。
//!
//! 对应官方 `AbstractContainerMenu` 和 `ChestMenu`、`HopperMenu`、`DispenserMenu`、
//! `ShulkerBoxMenu` 的 `quickMoveStack`。容器的内容在 [`crate::container`]，
//! 这里只管一名玩家和容器之间的那一部分菜单状态。

use std::collections::BTreeMap;

mod anvil;
pub(crate) mod bundle;
mod cartography;
mod enchantment;
mod enchantments;
pub(crate) mod grindstone;
mod item_patch;
mod loom;
pub(crate) mod station;
pub(crate) mod virtual_chest;
pub(crate) mod window;

use mc_bamboo_blocks::{BlockState, World, hopper::set_changed};
use mc_bamboo_core::{Aabb, BlockPos, Hand, Vec3};
use mc_bamboo_data::{BlockAncestor, blocks, registries::menu};
use mc_bamboo_protocol::{
    components::bundle as bundle_component,
    item::ItemStack,
    merchant::MerchantOffer,
    packet::play::{
        ContainerClose, ContainerInput, ContainerSetContent, ContainerSetSlot, GameMode,
        HashedStack, OpenScreen, SetCursorItem, SetPlayerInventory,
    },
    text::Component,
};
use tracing::{debug, warn};

use crate::{
    block_items,
    container::{self, CONTAINER_BUFFER, ContainerKind},
    inbound::PlayerId,
    interaction::rules,
    inventory::{HOTBAR_START, Inventory, OFF_HAND, menu_slot},
    lock,
    region::Region,
};

/// `state_id` 回绕的掩码，官方 `incrementStateId`。
const STATE_ID_MASK: i32 = 32767;
/// `Container.getMaxStackSize()` 的默认值，方块实体和玩家物品栏都没有覆盖它。
const CONTAINER_STACK_LIMIT: i32 = 99;
/// 双箱的行数，官方 `ChestMenu.sixRows`。
const DOUBLE_CHEST_ROWS: usize = 6;
/// 双箱的标题，官方 `ChestBlock.getName`。
const DOUBLE_CHEST_TITLE: &str = "container.chestDouble";
/// 物品栏菜单里快捷栏第一格的槽位，玩家部分的 36 格从这里开始。
const PLAYER_SLOTS: usize = 36;
/// 物品栏菜单里第一格的位置，`Inventory.slots` 是按菜单槽位存的。
pub(crate) const INVENTORY_MENU_START: usize = 9;
/// 商人菜单的结果格。
const RESULT_SLOT: usize = 2;

/// 菜单指向的方块。双箱要记住两半，打开和关闭都要作用在两边。
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    Single(BlockPos),
    Double {
        first: BlockPos,
        second: BlockPos,
    },
    EnderChest(BlockPos),
    /// 商人菜单指向的村民实体 ID。
    Villager(i32),
    /// 运输船 / 容器矿车菜单指向的实体 ID，物品栏在实体上、不在方块上。
    ///
    /// A chest boat / container cart entity id; its inventory lives on the entity.
    ContainerEntity(i32),
    /// Owned display copies only. No backing block, storage or loot table.
    Virtual(Box<virtual_chest::Chest>),
    /// 插件的自定义窗口，格子里的东西就在这里。 / A plugin's custom window, holding its own items.
    Window(Box<window::Window>),
    /// 插件的商人窗口，交易表在这里。 / A plugin's merchant window with its offers.
    Merchant(Box<window::Merchant>),
}

impl Target {
    /// 菜单涉及的全部位置，顺序就是槽位顺序。
    pub(crate) fn positions(&self) -> Vec<BlockPos> {
        match *self {
            Self::Single(pos) | Self::EnderChest(pos) => vec![pos],
            Self::Villager(_)
            | Self::ContainerEntity(_)
            | Self::Virtual(_)
            | Self::Window(_)
            | Self::Merchant(_) => Vec::new(),
            Self::Double { first, second } => vec![first, second],
        }
    }

    /// 这个位置是不是菜单指向的方块之一。
    pub(crate) fn contains(&self, pos: BlockPos) -> bool {
        self.positions().contains(&pos)
    }

    /// 商人菜单指向的村民实体 ID。
    pub(crate) fn villager(&self) -> Option<i32> {
        match *self {
            Self::Villager(id) => Some(id),
            _ => None,
        }
    }

    /// 运输船 / 容器矿车菜单指向的实体 ID。
    ///
    /// The chest boat / container cart entity id.
    pub(crate) fn entity_container(&self) -> Option<i32> {
        match *self {
            Self::ContainerEntity(id) => Some(id),
            _ => None,
        }
    }
}

/// 服务端认为客户端手里有的一份槽位内容，官方 `RemoteSlot.Synchronized`。
///
/// `expected` 是发出去的内容，`hash` 是客户端回传的摘要。两者只会有一个。
#[derive(Debug, Clone)]
struct RemoteSlot {
    expected: Option<ItemStack>,
    hash: Option<HashedStack>,
}

impl RemoteSlot {
    /// 新菜单的初始远程槽，官方构造菜单时就是空的。
    fn synchronized() -> Self {
        Self {
            expected: Some(ItemStack::empty()),
            hash: None,
        }
    }

    /// 记下发出去的内容，官方 `force`。
    fn force(&mut self, stack: &ItemStack) {
        self.expected = Some(stack.clone());
        self.hash = None;
    }

    /// 记下客户端说它现在有的内容，官方 `receive`。
    fn receive(&mut self, hash: HashedStack) {
        self.expected = None;
        self.hash = Some(hash);
    }

    /// 客户端手上的内容和本地一致吗。一致时把摘要升级成内容，官方 `matches`。
    fn matches(&mut self, local: &ItemStack) -> bool {
        if let Some(expected) = &self.expected {
            return stack_matches(expected, local);
        }
        if let Some(hash) = &self.hash
            && hashed_matches(hash, local)
        {
            self.expected = Some(local.clone());
            return true;
        }
        false
    }
}

/// 一名玩家打开着的菜单，官方 `AbstractContainerMenu` 加上具体子类的槽位布局。
#[derive(Clone)]
pub(crate) struct Menu {
    pub(crate) container_id: i32,
    kind: ContainerKind,
    pub(crate) target: Target,
    /// 容器自己的格数。玩家物品栏的 36 格另加在后面。
    container_size: usize,
    carried: ItemStack,
    pub(crate) state_id: i32,
    remote_slots: Vec<RemoteSlot>,
    remote_carried: RemoteSlot,
    quickcraft_status: i32,
    quickcraft_type: i32,
    quickcraft_slots: Vec<usize>,
    /// 工作台、熔炉、酿造台。有它时箱子那一套槽位不用。
    ///
    /// Crafting, furnace, and brewing. When set, the chest slot path is not used.
    pub(crate) station: Option<station::Station>,
    /// 商人菜单的三格和选中提示。
    pub(crate) merchant: Option<crate::merchant::MerchantMenu>,
    /// 运输船 / 运输矿车菜单最后一次看到载具时它的位置：打开时记下，每次 [`tick`] 载具
    /// 还在表里就刷新。载具离表后 `stopOpen` 照官方仍在它最后的 `position()` 发
    /// `CONTAINER_CLOSE`，这时用这一份。
    ///
    /// Where a chest boat / chest cart menu last saw its vehicle: recorded on open and
    /// refreshed by every [`tick`] while the vehicle is in the table. Once the vehicle has
    /// left, vanilla `stopOpen` still posts `CONTAINER_CLOSE` at its last `position()`, which
    /// this copy stands in for.
    vehicle_position: Option<Vec3>,
    /// 正在问这次点击的 `WindowClick`。 / Its `WindowClick` is being asked.
    clicking: bool,
    /// 点击回调里开的窗口，这次点击做完再换上去。 / Opened inside a click, shown once the click is done.
    next: Option<Box<window::Pending>>,
}

impl Menu {
    /// 事件里报的位置：双箱是靠前的那一半。 / Where events place it; a double chest is its first half.
    fn place(&self) -> crate::plugin::Place {
        use crate::plugin::Place;
        if let Some(entity) = self.station.as_ref().and_then(station::Station::mounted) {
            return Place::Entity(entity);
        }
        match self.target {
            Target::Single(pos) | Target::Double { first: pos, .. } | Target::EnderChest(pos) => {
                Place::Block(pos)
            }
            Target::Villager(id) | Target::ContainerEntity(id) => Place::Entity(id),
            Target::Virtual(_) | Target::Window(_) | Target::Merchant(_) => Place::Nowhere,
        }
    }

    /// 当前菜单的光标物品（`AbstractContainerMenu.getCarried`）。
    ///
    /// The active menu's cursor stack (`AbstractContainerMenu.getCarried`).
    pub(crate) fn carried(&self) -> &ItemStack {
        self.station
            .as_ref()
            .map_or(&self.carried, station::Station::carried)
    }

    /// `AbstractContainerMenu.setCarried`：下一次 `broadcastChanges` 把新光标发给客户端。
    ///
    /// `AbstractContainerMenu.setCarried`: the next `broadcastChanges` sends the new cursor.
    pub(crate) fn set_carried(&mut self, stack: ItemStack) {
        match self.station.as_mut() {
            Some(station) => station.set_carried(stack),
            None => self.carried = stack,
        }
    }

    fn new(container_id: i32, kind: ContainerKind, target: Target, container_size: usize) -> Self {
        let slots_len = container_size + PLAYER_SLOTS;
        Self {
            container_id,
            kind,
            target,
            container_size,
            carried: ItemStack::empty(),
            state_id: 0,
            remote_slots: vec![RemoteSlot::synchronized(); slots_len],
            remote_carried: RemoteSlot::synchronized(),
            quickcraft_status: 0,
            quickcraft_type: 0,
            quickcraft_slots: Vec::new(),
            station: None,
            merchant: None,
            vehicle_position: None,
            clicking: false,
            next: None,
        }
    }

    /// 一个商人菜单：三格容器、玩家 36 格。
    pub(crate) fn merchant(container_id: i32, villager: i32) -> Self {
        let mut menu = Self::new(
            container_id,
            ContainerKind::Chest,
            Target::Villager(villager),
            3,
        );
        menu.merchant = Some(crate::merchant::MerchantMenu {
            villager,
            selection_hint: 0,
            payment: [ItemStack::empty(), ItemStack::empty()],
            result: ItemStack::empty(),
            active: None,
        });
        menu
    }

    /// 运输船 / 容器矿车的菜单：容器格在实体上，玩家的 36 格另加在后面。
    ///
    /// A chest boat / container cart menu: the container slots live on the entity,
    /// with the player's 36 slots appended.
    pub(crate) fn entity_container_menu(
        container_id: i32,
        kind: ContainerKind,
        entity: i32,
        position: Vec3,
    ) -> Self {
        let mut menu = Self::new(
            container_id,
            kind,
            Target::ContainerEntity(entity),
            kind.slots(),
        );
        menu.vehicle_position = Some(position);
        menu
    }

    /// 菜单一共有多少格。
    fn slots_len(&self) -> usize {
        self.container_size + PLAYER_SLOTS
    }

    /// 官方 `incrementStateId`。
    fn next_state_id(&mut self) -> i32 {
        self.state_id = (self.state_id + 1) & STATE_ID_MASK;
        self.state_id
    }

    /// 官方 `isValidSlotIndex`。注意负数里只有 -1 和 -999 是特殊的，别的负数也会通过这里。
    fn valid_slot_index(&self, slot: i16) -> bool {
        slot == -1 || slot == -999 || i32::from(slot) < self.slots_len() as i32
    }

    /// 官方 `broadcastChanges` 里槽位的那一半：和远程槽不一致的格记下发出去过，
    /// 返回要发的 state_id、槽位和内容。
    fn take_slot_changes(&mut self, slots: &[ItemStack]) -> Vec<(i32, usize, ItemStack)> {
        let mut changes = Vec::new();
        for (index, current) in slots.iter().enumerate().take(self.slots_len()) {
            if !self.remote_slots[index].matches(current) {
                self.remote_slots[index].force(current);
                changes.push((self.next_state_id(), index, current.clone()));
            }
        }
        changes
    }

    /// 官方 `broadcastChanges` 里光标的那一半。
    fn take_carried_change(&mut self) -> Option<ItemStack> {
        if self.remote_carried.matches(&self.carried) {
            return None;
        }
        self.remote_carried.force(&self.carried);
        Some(self.carried.clone())
    }

    /// 官方 `sendAllDataToRemote`：每个槽都记成发出去过，返回这一包的 state_id。
    fn take_full_state(&mut self, slots: &[ItemStack]) -> i32 {
        for (index, stack) in slots.iter().enumerate().take(self.slots_len()) {
            self.remote_slots[index].force(stack);
        }
        self.remote_carried.force(&self.carried);
        self.next_state_id()
    }
}

/// 一次点击的全部字段，官方 `ServerboundContainerClickPacket`。
pub(crate) struct ClickPacket {
    pub(crate) container_id: i32,
    pub(crate) state_id: i32,
    pub(crate) slot: i16,
    pub(crate) button: i8,
    pub(crate) input: ContainerInput,
    pub(crate) changed_slots: BTreeMap<i16, HashedStack>,
    pub(crate) carried: HashedStack,
}

/// 商人菜单借给点击逻辑的那部分：交易表和选中提示。结果格是 `container[2]`，
/// 只读、取出时完成交易。
///
/// The merchant menu state the click logic borrows: the offers and the selection
/// hint. `container[2]` is the read-only result slot, taken to complete the trade.
struct MerchantCtx<'a> {
    offers: &'a mut [MerchantOffer],
    selection_hint: &'a mut i32,
    /// 这次点击里商人怎么应付款格的变化。
    ///
    /// How the merchant answers the payment changes of this click.
    answer: &'a mut crate::merchant::Answer,
}

/// 点击时菜单和物品栏的联合视图，对应官方 `doClick` 里能碰到的东西。
pub(crate) struct Ctx<'a> {
    kind: ContainerKind,
    container_size: usize,
    container: &'a mut [ItemStack],
    inventory: &'a mut Inventory,
    carried: &'a mut ItemStack,
    quickcraft_status: &'a mut i32,
    quickcraft_type: &'a mut i32,
    quickcraft_slots: &'a mut Vec<usize>,
    creative: bool,
    /// 这次点击丢掉的物品，点击结束后再生成实体。
    ///
    /// Stacks thrown by this click. Entities are spawned after the click finishes.
    thrown: &'a mut Vec<ItemStack>,
    /// 商人菜单。`None` 是普通容器。
    merchant: Option<MerchantCtx<'a>>,
    /// 插件窗口的格子规则。`None` 是官方的菜单。 / Slot rules of a plugin window, `None` for vanilla menus.
    rules: Option<window::Rules<'a>>,
    /// 这次点击要播的收纳袋音效，点击结束后按官方的位置和音高发出去。
    sounds: &'a mut Vec<bundle::Sound>,
}

impl Ctx<'_> {
    fn slots_len(&self) -> usize {
        self.container_size + PLAYER_SLOTS
    }

    /// 菜单里的槽位换算成 `Inventory.slots` 的下标，玩家部分从菜单的第 9 格开始。
    fn inv_slot(&self, index: usize) -> usize {
        index - self.container_size + INVENTORY_MENU_START
    }

    /// 这个槽现在的物品。
    fn get(&self, index: usize) -> ItemStack {
        self.container_or_inventory(index).clone()
    }

    fn container_or_inventory(&self, index: usize) -> &ItemStack {
        if index < self.container_size {
            &self.container[index]
        } else {
            &self.inventory.slots[self.inv_slot(index)]
        }
    }

    fn set(&mut self, index: usize, stack: ItemStack) {
        if index < self.container_size {
            self.container[index] = stack;
            if index < RESULT_SLOT {
                self.ask_merchant();
            }
        } else {
            let slot = self.inv_slot(index);
            self.inventory.slots[slot] = stack;
        }
    }

    /// 官方 `Slot.mayPlace`。只有潜影盒的槽拒绝潜影盒；商人菜单的结果格（2）只读。
    fn may_place(&self, index: usize, stack: &ItemStack) -> bool {
        if self.is_result(index) {
            return false;
        }
        if let Some(rules) = &self.rules {
            return rules.may_place(index);
        }
        if self.kind != ContainerKind::ShulkerBox || index >= self.container_size {
            return true;
        }
        !is_shulker_box_item(stack)
    }

    /// 官方 `Slot.mayPickup`，这些菜单里恒为真；只有插件窗口的格子会不让拿。
    /// Vanilla `Slot.mayPickup`, always true in these menus; only plugin windows refuse.
    fn may_pickup(&self, index: usize) -> bool {
        self.rules
            .as_ref()
            .is_none_or(|rules| rules.may_take(index))
    }

    /// 这一格是不是商人菜单的结果格（`MerchantResultSlot`）。
    ///
    /// Whether this is the merchant menu's result slot (`MerchantResultSlot`).
    fn is_result(&self, index: usize) -> bool {
        self.merchant.is_some() && index == RESULT_SLOT
    }

    /// 结果格被取走之后：`MerchantResultSlot.onTake` 扣付款、记一次使用，付款格的
    /// `setItem` 再触发 `updateSellItem` 把结果格按剩下的付款重新填上。
    ///
    /// After the result leaves its slot: `MerchantResultSlot.onTake` charges the
    /// payment and counts one use, then `setItem` on the payment slots runs
    /// `updateSellItem`, refilling the result from what is left.
    fn on_result_taken(&mut self) {
        self.merchant_take();
        self.settle_merchant();
    }

    /// `MerchantResultSlot` 的 `tryRemove`：`mayPlace` 为假所以 `allowModification` 为假，
    /// 拿不下整堆就不给；`MerchantContainer.removeItem(2, n)` 不管 `n` 都给整堆。
    /// 取走就算成交。
    ///
    /// `tryRemove` on a `MerchantResultSlot`: `mayPlace` is false, so
    /// `allowModification` is false and nothing leaves unless the whole stack fits;
    /// `MerchantContainer.removeItem(2, n)` gives the whole stack whatever `n` is.
    /// Taking it completes the trade.
    fn try_remove_result(&mut self, amount: i32, max_amount: i32) -> Option<ItemStack> {
        let current = self.get(RESULT_SLOT);
        if current.is_empty() || max_amount < current.count || amount.min(max_amount) <= 0 {
            return None;
        }
        self.set(RESULT_SLOT, ItemStack::empty());
        self.on_result_taken();
        Some(current)
    }

    /// `MerchantMenu.quickMoveStack`：结果格从后往前搬进玩家的 36 格并成交；付款格从前
    /// 往后搬进 36 格；背包和快捷栏之间互相搬。物品栏里的东西从不进付款格和结果格。
    ///
    /// `MerchantMenu.quickMoveStack`: the result moves into the player's 36 slots back
    /// to front and completes the trade; a payment moves into them front to back; the
    /// inventory and the hotbar move into each other. Nothing from the inventory ever
    /// enters the payment or result slots.
    fn quick_move_merchant(&mut self, index: usize) -> ItemStack {
        const INVENTORY_END: usize = 30;
        let clicked = self.get(index);
        if clicked.is_empty() {
            return ItemStack::empty();
        }
        let mut stack = clicked.clone();
        let end = self.slots_len();
        let start = self.container_size;
        let moved = match index {
            RESULT_SLOT => self.move_item_stack_to(&mut stack, start, end, true),
            0 | 1 => self.move_item_stack_to(&mut stack, start, end, false),
            _ if index < INVENTORY_END => {
                self.move_item_stack_to(&mut stack, INVENTORY_END, end, false)
            }
            _ => self.move_item_stack_to(&mut stack, start, INVENTORY_END, false),
        };
        if !moved {
            return ItemStack::empty();
        }
        self.set(index, stack.clone());
        if stack.count == clicked.count {
            return ItemStack::empty();
        }
        if index == RESULT_SLOT {
            self.on_result_taken();
        }
        clicked
    }

    /// 取出结果格后完成交易（`MerchantResultSlot.onTake` 的扣付款 + 使用次数）。
    fn merchant_take(&mut self) {
        let Some(merchant) = &mut self.merchant else {
            return;
        };
        let a = self.container[0].clone();
        let b = self.container[1].clone();
        let Some(index) =
            crate::merchant::active_offer_index(merchant.offers, &a, &b, *merchant.selection_hint)
        else {
            return;
        };
        let mut a = a;
        let mut b = b;
        let offer = &merchant.offers[index];
        if !(crate::merchant::offer_take(offer, &mut a, &mut b)
            || crate::merchant::offer_take(offer, &mut b, &mut a))
        {
            return;
        }
        self.container[0] = a;
        self.container[1] = b;
        merchant.offers[index].uses += 1;
        merchant.answer.traded();
    }

    /// 商人菜单点击后重算结果格（`MerchantContainer.updateSellItem`）。
    fn settle_merchant(&mut self) {
        let Some(merchant) = &self.merchant else {
            return;
        };
        let a = self.container[0].clone();
        let b = self.container[1].clone();
        self.container[2] =
            crate::merchant::active_offer_index(merchant.offers, &a, &b, *merchant.selection_hint)
                .map(|index| merchant.offers[index].result.clone())
                .unwrap_or_else(ItemStack::empty);
    }

    /// `MerchantContainer.updateSellItem` 通知商人的那一半：付款格变了，商人会应一声。
    ///
    /// The half of `MerchantContainer.updateSellItem` that notifies the merchant, who may answer
    /// a change of the payment slots.
    fn ask_merchant(&mut self) {
        if let Some(merchant) = &mut self.merchant {
            merchant.answer.update(
                merchant.offers,
                &self.container[0],
                &self.container[1],
                *merchant.selection_hint,
            );
        }
    }

    /// 官方 `Slot.tryRemove`，`allowModification` 和 `mayPickup` 在我们的槽上恒为真。
    fn try_remove(&mut self, index: usize, amount: i32, max_amount: i32) -> Option<ItemStack> {
        if self.is_result(index) {
            return self.try_remove_result(amount, max_amount);
        }
        let amount = amount.min(max_amount);
        let current = self.get(index);
        if current.is_empty() || amount <= 0 || !self.may_pickup(index) {
            return None;
        }
        let taken = copy_with_count(&current, amount.min(current.count));
        let leftover = current.count - taken.count;
        if leftover <= 0 {
            self.set(index, ItemStack::empty());
        } else {
            self.set(index, copy_with_count(&current, leftover));
        }
        Some(taken)
    }

    /// 官方 `Slot.safeTake`。`onTake` 对我们什么也不做。
    fn safe_take(&mut self, index: usize, amount: i32) -> ItemStack {
        self.try_remove(index, amount, i32::MAX)
            .unwrap_or_else(ItemStack::empty)
    }

    /// 官方 `Slot.safeClone`：克隆一份满堆。
    fn safe_clone(&mut self, index: usize) -> ItemStack {
        let current = self.get(index);
        if current.is_empty() || !self.may_pickup(index) {
            return ItemStack::empty();
        }
        copy_with_count(&current, item_max(&current))
    }

    /// 官方 `Slot.safeInsert`。返回没放进槽里的剩余物品。
    fn safe_insert(&mut self, index: usize, mut input: ItemStack, amount: i32) -> ItemStack {
        if input.is_empty() || !self.may_place(index, &input) {
            return input;
        }
        let slot_stack = self.get(index);
        let transferable = amount
            .min(input.count)
            .min(stack_limit(&input) - slot_stack.count);
        if transferable <= 0 {
            return input;
        }
        if slot_stack.is_empty() {
            self.set(index, copy_with_count(&input, transferable));
        } else if is_same_item_same_components(&slot_stack, &input) {
            let mut grown = slot_stack;
            grown.count += transferable;
            self.set(index, grown);
        } else {
            return input;
        }
        input.count -= transferable;
        if input.count <= 0 {
            ItemStack::empty()
        } else {
            input
        }
    }

    /// 官方 `moveItemStackTo`。合并同种物品，然后找一个空格放下。
    fn move_item_stack_to(
        &mut self,
        stack: &mut ItemStack,
        start: usize,
        end: usize,
        backwards: bool,
    ) -> bool {
        let mut anything_changed = false;
        if is_stackable(stack) {
            let mut dest = if backwards {
                end as i64 - 1
            } else {
                start as i64
            };
            while !stack.is_empty() && in_range(dest, start, end, backwards) {
                let target = self.get(dest as usize);
                // 官方往现成的堆里叠时不问 `mayPlace`，插件窗口要问，别叠进只给看的图标。
                // Vanilla merges without asking `mayPlace`; a plugin window must, or items would
                // merge into a display icon.
                if !target.is_empty()
                    && is_same_item_same_components(stack, &target)
                    && (self.rules.is_none() || self.may_place(dest as usize, stack))
                {
                    let total = target.count + stack.count;
                    let max = stack_limit(&target);
                    if total <= max {
                        let mut merged = target;
                        merged.count = total;
                        self.set(dest as usize, merged);
                        *stack = ItemStack::empty();
                        anything_changed = true;
                    } else if target.count < max {
                        let added = max - target.count;
                        stack.count -= added;
                        if stack.count <= 0 {
                            *stack = ItemStack::empty();
                        }
                        let mut merged = target;
                        merged.count = max;
                        self.set(dest as usize, merged);
                        anything_changed = true;
                    }
                }
                dest += if backwards { -1 } else { 1 };
            }
        }

        if !stack.is_empty() {
            let mut dest = if backwards {
                end as i64 - 1
            } else {
                start as i64
            };
            while in_range(dest, start, end, backwards) {
                let index = dest as usize;
                if self.get(index).is_empty() && self.may_place(index, stack) {
                    let amount = stack.count.min(stack_limit(stack));
                    let taken = split(stack, amount);
                    self.set(index, taken);
                    anything_changed = true;
                    break;
                }
                dest += if backwards { -1 } else { 1 };
            }
        }
        anything_changed
    }

    /// 各个菜单的 `quickMoveStack`。容器侧移到物品栏，物品栏侧移到容器。
    fn quick_move(&mut self, index: usize) -> ItemStack {
        if self.merchant.is_some() {
            return self.quick_move_merchant(index);
        }
        let clicked = self.get(index);
        if clicked.is_empty() || !self.may_pickup(index) {
            return ItemStack::empty();
        }
        let mut stack = clicked.clone();
        let moved = if index < self.container_size {
            self.move_item_stack_to(&mut stack, self.container_size, self.slots_len(), true)
        } else {
            self.move_item_stack_to(&mut stack, 0, self.container_size, false)
        };
        if !moved {
            return ItemStack::empty();
        }
        // 官方的 `moveItemStackTo` 直接改槽里那堆物品，来源格自动只剩没搬走的部分。
        // 这里搬的是副本，剩下多少都要写回去，否则没搬完的那部分会凭空复制一份。
        self.set(index, stack.clone());
        // `DispenserMenu` 比别的菜单多这一句。
        if matches!(self.kind, ContainerKind::Dispenser | ContainerKind::Dropper)
            && stack.count == clicked.count
        {
            return ItemStack::empty();
        }
        clicked
    }

    /// 官方 `Inventory.add`：先找能叠上去的槽，再找空格。腾不出地方时返回 `false`，
    /// 没放进去的数量留在 `stack` 里。
    ///
    /// Vanilla `Inventory.add`. Returns `false` when room runs out; what did not fit
    /// stays in `stack`.
    fn add_to_inventory(&mut self, stack: &mut ItemStack) -> bool {
        if stack.is_empty() {
            return false;
        }
        let mut last;
        loop {
            last = stack.count;
            stack.count = self.add_resource(stack);
            if stack.is_empty() || stack.count >= last {
                break;
            }
        }
        if stack.count == last && self.creative {
            stack.count = 0;
            return true;
        }
        stack.count < last
    }

    /// 官方 `Inventory.addResource`，返回还剩下的数量。
    fn add_resource(&mut self, stack: &ItemStack) -> i32 {
        let slot =
            remaining_space_slot(self.inventory, stack).or_else(|| free_slot(self.inventory));
        match slot {
            None => stack.count,
            Some(slot) => add_resource_to(self.inventory, slot, stack),
        }
    }
}

/// 这个下标在 `start..end` 里（`backwards` 时从 `end - 1` 往下数）。
fn in_range(dest: i64, start: usize, end: usize, backwards: bool) -> bool {
    if backwards {
        dest >= start as i64
    } else {
        dest < end as i64
    }
}

/// 官方的一次 `doClick`。`slot_index` 和 `button` 是网络上的原值，可以是负数。
fn do_click(ctx: &mut Ctx, slot_index: i32, button: i32, input: ContainerInput) {
    // 官方 `tryItemClickBehaviourOverride` 只在 PICKUP 分支调用，QUICK_MOVE
    // 不经过它；`getClickAction(0/1)` 也只在这两个 button 上有定义。
    if input == ContainerInput::Pickup
        && let Some(index) = positive_index(ctx, slot_index)
        && (matches!(button, 0 | 1))
    {
        let mut sounds = Vec::new();
        let handled = bundle::try_click(ctx, slot_index, button, input, &mut sounds);
        for kind in sounds {
            ctx.sounds.push(kind);
        }
        if handled {
            if ctx.merchant.is_some() {
                ctx.settle_merchant();
                if index <= RESULT_SLOT {
                    ctx.ask_merchant();
                }
            }
            return;
        }
    }
    if input == ContainerInput::QuickCraft {
        quick_craft(ctx, slot_index, button);
    } else if *ctx.quickcraft_status != 0 {
        reset_quick_craft(ctx);
    } else if matches!(input, ContainerInput::Pickup | ContainerInput::QuickMove)
        && is_container_click_button(button)
    {
        pickup_or_quick_move(ctx, slot_index, button, input == ContainerInput::QuickMove);
    } else if input == ContainerInput::Swap && (is_hotbar_button(button) || button == 40) {
        swap_with_inventory(ctx, slot_index, button);
    } else if input == ContainerInput::Clone
        && ctx.creative
        && ctx.carried.is_empty()
        && slot_index >= 0
    {
        clone_slot(ctx, slot_index);
    } else if input == ContainerInput::Throw && ctx.carried.is_empty() && slot_index >= 0 {
        throw_slot(ctx, slot_index, button);
    } else if input == ContainerInput::PickupAll && slot_index >= 0 {
        pickup_all(ctx, slot_index, button);
    }
    // 商人菜单点击后重算结果格。
    if ctx.merchant.is_some() {
        ctx.settle_merchant();
    }
}

fn pickup_or_quick_move(ctx: &mut Ctx, slot_index: i32, button: i32, quick: bool) {
    if slot_index == -999 {
        // 官方 `player.drop(carried, true)`：左键丢出整堆，右键丢出一个。
        // Vanilla `player.drop(carried, true)`: a left click drops the whole stack,
        // a right click drops one.
        if !ctx.carried.is_empty() {
            let dropped = if button == 0 {
                std::mem::take(ctx.carried)
            } else {
                split(ctx.carried, 1)
            };
            ctx.thrown.push(dropped);
        }
        return;
    }
    let Some(index) = positive_index(ctx, slot_index) else {
        return;
    };
    if quick {
        // `AbstractContainerMenu.doClick` 的 QUICK_MOVE 分支是一个循环：结果格取走后
        // `slotsChanged` 按剩余付款重新填结果，Shift 点一下会一直交易到付款不够或
        // 背包放不下为止。
        let mut clicked = ctx.quick_move(index);
        while !clicked.is_empty() && is_same_item(&ctx.get(index), &clicked) {
            clicked = ctx.quick_move(index);
        }
    } else {
        pickup(ctx, index, button == 0);
        // `doClick` 的 PICKUP 分支末尾总有 `slot.setChanged()`，商人菜单的三格据此再更新一次。
        // The PICKUP branch of `doClick` always ends in `slot.setChanged()`, one more update for
        // the three merchant slots.
        if index <= RESULT_SLOT {
            ctx.ask_merchant();
        }
    }
}

fn pickup(ctx: &mut Ctx, index: usize, primary: bool) {
    let clicked = ctx.get(index);
    let carried = ctx.carried.clone();
    if clicked.is_empty() {
        if !carried.is_empty() {
            let amount = if primary { carried.count } else { 1 };
            *ctx.carried = ctx.safe_insert(index, carried, amount);
        }
    } else if !ctx.may_pickup(index) {
        // 只能放的格子还可以往同样的一堆上加。 / A place-only slot still takes more of the same.
        if !carried.is_empty() && is_same_item_same_components(&clicked, &carried) {
            let amount = if primary { carried.count } else { 1 };
            *ctx.carried = ctx.safe_insert(index, carried, amount);
        }
    } else if carried.is_empty() {
        let amount = if primary {
            clicked.count
        } else {
            (clicked.count + 1) / 2
        };
        // 商人的结果格在 `try_remove` 里整堆取出并成交。
        // A merchant result leaves whole and completes the trade inside `try_remove`.
        if let Some(taken) = ctx.try_remove(index, amount, i32::MAX) {
            *ctx.carried = taken;
        }
    } else if ctx.may_place(index, &carried) {
        if is_same_item_same_components(&clicked, &carried) {
            let amount = if primary { carried.count } else { 1 };
            *ctx.carried = ctx.safe_insert(index, carried, amount);
        } else if carried.count <= stack_limit(&carried) {
            *ctx.carried = clicked;
            ctx.set(index, carried);
        }
    } else if is_same_item_same_components(&clicked, &carried) {
        let max_amount = item_max(&carried) - carried.count;
        if let Some(taken) = ctx.try_remove(index, clicked.count, max_amount) {
            ctx.carried.count += taken.count;
        }
    }
}

fn swap_with_inventory(ctx: &mut Ctx, slot_index: i32, button: i32) {
    let Some(index) = positive_index(ctx, slot_index) else {
        return;
    };
    let Some(source_slot) = swap_slot(button) else {
        return;
    };
    let source = ctx.inventory.slots[source_slot].clone();
    // 交换和「放不下时收进物品栏」都会把容器格里的物品搬进这名玩家的物品栏。
    let target = ctx.get(index);
    if source.is_empty() && target.is_empty() {
        return;
    }
    if !target.is_empty() && !ctx.may_pickup(index)
        || !source.is_empty()
            && ctx
                .rules
                .is_some_and(|rules| !rules.may_take(ctx.container_size))
    {
        return;
    }
    if source.is_empty() {
        // `mayPickup` 在我们的槽上恒为真，`onSwapCraft` 什么也不做；`onTake` 只有商人的
        // 结果格有事做：成交。
        // `mayPickup` is always true here and `onSwapCraft` does nothing; `onTake` only
        // matters for a merchant result, where it completes the trade.
        ctx.inventory.slots[source_slot] = target;
        ctx.set(index, ItemStack::empty());
        if ctx.is_result(index) {
            ctx.on_result_taken();
        }
    } else if target.is_empty() {
        if ctx.may_place(index, &source) {
            let max = stack_limit(&source);
            if source.count > max {
                let taken = split(&mut ctx.inventory.slots[source_slot], max);
                ctx.set(index, taken);
            } else {
                ctx.inventory.slots[source_slot] = ItemStack::empty();
                ctx.set(index, source);
            }
        }
    } else if ctx.may_place(index, &source) {
        let max = stack_limit(&source);
        if source.count > max {
            let taken = split(&mut ctx.inventory.slots[source_slot], max);
            ctx.set(index, taken);
            // 官方：`if (!inventory.add(target)) player.drop(target, true)`。
            // Vanilla: `if (!inventory.add(target)) player.drop(target, true)`.
            let mut target = target;
            if !ctx.add_to_inventory(&mut target) && !target.is_empty() {
                ctx.thrown.push(target);
            }
        } else {
            ctx.inventory.slots[source_slot] = target;
            ctx.set(index, source);
        }
    }
}

fn clone_slot(ctx: &mut Ctx, slot_index: i32) {
    let Some(index) = positive_index(ctx, slot_index) else {
        return;
    };
    let cloned = ctx.safe_clone(index);
    if !cloned.is_empty() {
        *ctx.carried = cloned;
    }
}

fn throw_slot(ctx: &mut Ctx, slot_index: i32, button: i32) {
    let Some(index) = positive_index(ctx, slot_index) else {
        return;
    };
    let amount = if button == 0 { 1 } else { ctx.get(index).count };
    let mut item = ctx.safe_take(index, amount);
    // 每一堆单独丢出。空堆不生成实体，也不取玩家的随机数。
    // Each taken stack is thrown on its own. An empty stack spawns nothing and draws no player random.
    if !item.is_empty() {
        ctx.thrown.push(item.clone());
    }
    if button == 1 {
        while !item.is_empty() && is_same_item(&ctx.get(index), &item) {
            item = ctx.safe_take(index, amount);
            if !item.is_empty() {
                ctx.thrown.push(item.clone());
            }
        }
    }
}

fn pickup_all(ctx: &mut Ctx, slot_index: i32, button: i32) {
    let Some(index) = positive_index(ctx, slot_index) else {
        return;
    };
    let target = ctx.get(index);
    // `mayPickup` 恒为真，所以只有点在空格上时才会收集。
    if ctx.carried.is_empty() || !target.is_empty() {
        return;
    }
    // `MerchantMenu.canTakeItemForPickAll` 恒为假：商人菜单里双击什么也收不到，
    // 结果格的预览尤其不能被收走。
    // `MerchantMenu.canTakeItemForPickAll` is always false: a double click collects
    // nothing in a merchant menu, least of all the result preview.
    if ctx.merchant.is_some() {
        return;
    }
    let start: i64 = if button == 0 {
        0
    } else {
        ctx.slots_len() as i64 - 1
    };
    let step: i64 = if button == 0 { 1 } else { -1 };
    for pass in 0..2 {
        let mut cursor = start;
        while cursor >= 0
            && (cursor as usize) < ctx.slots_len()
            && ctx.carried.count < item_max(ctx.carried)
        {
            let index = cursor as usize;
            let item = ctx.get(index);
            if !item.is_empty()
                && can_item_quick_replace(ctx, index, ctx.carried, true)
                && (pass != 0 || item.count != item_max(&item))
            {
                let max_amount = item_max(ctx.carried) - ctx.carried.count;
                if let Some(removed) = ctx.try_remove(index, item.count, max_amount) {
                    ctx.carried.count += removed.count;
                }
            }
            cursor += step;
        }
    }
}

fn quick_craft(ctx: &mut Ctx, slot_index: i32, button: i32) {
    let expected_status = *ctx.quickcraft_status;
    let status = button & 3;
    *ctx.quickcraft_status = status;
    if ((expected_status != 1 || status != 2) && expected_status != status)
        || ctx.carried.is_empty()
    {
        reset_quick_craft(ctx);
    } else if status == 0 {
        let kind = (button >> 2) & 3;
        *ctx.quickcraft_type = kind;
        if kind == 0 || kind == 1 || (kind == 2 && ctx.creative) {
            *ctx.quickcraft_status = 1;
            ctx.quickcraft_slots.clear();
        } else {
            reset_quick_craft(ctx);
        }
    } else if status == 1 {
        let Some(index) = positive_index(ctx, slot_index) else {
            return;
        };
        let carried = ctx.carried.clone();
        if can_item_quick_replace(ctx, index, &carried, true)
            && ctx.may_place(index, &carried)
            && (*ctx.quickcraft_type == 2 || carried.count > ctx.quickcraft_slots.len() as i32)
            // 官方用的是 Set<Slot>，同一个槽位拖过两次只算一次。
            && !ctx.quickcraft_slots.contains(&index)
        {
            ctx.quickcraft_slots.push(index);
        }
    } else if status == 2 {
        finish_quick_craft(ctx);
    } else {
        reset_quick_craft(ctx);
    }
}

fn finish_quick_craft(ctx: &mut Ctx) {
    if !ctx.quickcraft_slots.is_empty() {
        if ctx.quickcraft_slots.len() == 1 {
            let index = ctx.quickcraft_slots[0];
            reset_quick_craft(ctx);
            do_click(
                ctx,
                index as i32,
                *ctx.quickcraft_type,
                ContainerInput::Pickup,
            );
            return;
        }
        let source = ctx.carried.clone();
        if source.is_empty() {
            reset_quick_craft(ctx);
            return;
        }
        let size = ctx.quickcraft_slots.len();
        let mut remaining = ctx.carried.count;
        for slot in 0..size {
            let index = ctx.quickcraft_slots[slot];
            let carried = ctx.carried.clone();
            if can_item_quick_replace(ctx, index, &carried, true)
                && ctx.may_place(index, &carried)
                && (*ctx.quickcraft_type == 2 || carried.count >= size as i32)
            {
                let carry = ctx.get(index).count;
                let max_size = item_max(&source);
                let new_count =
                    (place_count(size, *ctx.quickcraft_type, &source) + carry).min(max_size);
                remaining -= new_count - carry;
                ctx.set(index, copy_with_count(&source, new_count));
            }
        }
        let mut result = source;
        result.count = remaining;
        *ctx.carried = if result.count <= 0 {
            ItemStack::empty()
        } else {
            result
        };
    }
    reset_quick_craft(ctx);
}

fn reset_quick_craft(ctx: &mut Ctx) {
    *ctx.quickcraft_status = 0;
    ctx.quickcraft_slots.clear();
}

fn is_container_click_button(button: i32) -> bool {
    button == 0 || button == 1
}

fn is_hotbar_button(button: i32) -> bool {
    (0..9).contains(&button)
}

/// 数字键和 F 对应的物品栏槽位，参数是官方 `Inventory` 的下标。
fn swap_slot(button: i32) -> Option<usize> {
    if is_hotbar_button(button) {
        Some(HOTBAR_START + button as usize)
    } else if button == 40 {
        Some(OFF_HAND)
    } else {
        None
    }
}

fn positive_index(ctx: &Ctx, slot_index: i32) -> Option<usize> {
    usize::try_from(slot_index)
        .ok()
        .filter(|&index| index < ctx.slots_len())
}

/// 官方 `canItemQuickReplace`。
fn can_item_quick_replace(ctx: &Ctx, index: usize, stack: &ItemStack, ignore_size: bool) -> bool {
    let target = ctx.get(index);
    if target.is_empty() {
        return true;
    }
    is_same_item_same_components(stack, &target)
        && target.count + if ignore_size { 0 } else { stack.count } <= item_max(stack)
}

/// 官方 `getQuickCraftPlaceCount`。
fn place_count(size: usize, kind: i32, stack: &ItemStack) -> i32 {
    match kind {
        0 => (stack.count as f32 / size as f32).floor() as i32,
        1 => 1,
        2 => item_max(stack),
        _ => stack.count,
    }
}

/// 打开一个容器方块，对应官方 `useWithoutItem` 里的 `player.openMenu`。
///
/// 打不开（不是容器、被挡住、潜影盒被挡住）时返回 `false`，调用方据此判断有没有菜单。
pub(crate) fn open_block(region: &mut Region, id: PlayerId, pos: BlockPos) -> bool {
    open_block_with_resolver(region, id, pos, None)
}

pub(crate) fn open_block_with_exploration_maps(
    region: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    maps: &mut crate::exploration_map::chest::ChestMaps,
    store: &mut crate::map::MapStore,
) -> bool {
    let resolve = std::cell::RefCell::new((maps, store));
    open_block_with_resolver(
        region,
        id,
        pos,
        Some(&|request| {
            let (maps, store) = &mut *resolve.borrow_mut();
            let query = crate::exploration_map::chest::MapQuery::from_request(request);
            let prepared = maps.get_mut(&query)?.take()?;
            let map_id = store.next_map_id();
            store.insert(map_id, prepared.data);
            Some(mc_bamboo_loot::ExplorationMapResult {
                map_id,
                target_x: prepared.target.x,
                target_z: prepared.target.z,
            })
        }),
    )
}

fn open_block_with_resolver(
    region: &mut Region,
    id: PlayerId,
    pos: BlockPos,
    explorer: Option<&crate::exploration_map::ResolveMap<'_>>,
) -> bool {
    // 合成器有 `CrafterMenu`（九格加只读结果格和 10 个数据槽），走工作台那套，不走箱子。
    //
    // A crafter has a `CrafterMenu` (nine slots, a read-only result slot and ten data slots),
    // so it uses the workstation path rather than the chest one.
    let Some(kind) = container::kind_at(region, pos).filter(|&kind| kind != ContainerKind::Crafter)
    else {
        return station::try_open(region, id, pos);
    };
    if !region.players.contains_key(&id) {
        return false;
    }
    let Some((target, container_size, menu_type, title)) = menu_shape(region, pos, kind) else {
        return false;
    };
    // 官方各容器 `useWithoutItem` 在 `openMenu` 之后无条件 `awardStat(Stats.X)`：
    // `menu_shape` 成功即官方守卫通过；锁在 `createMenu` 里查、不影响统计；旁观者走
    // `getMenuProvider` 分支不记统计。所以接线在锁检查之前、排除旁观者。
    //
    // Vanilla `useWithoutItem` awards `Stats.X` unconditionally after `openMenu`:
    // `menu_shape` succeeding means the guard passed, the lock is checked in
    // `createMenu` and does not affect the stat, and spectators use the
    // `getMenuProvider` branch and award nothing. So this sits before the lock
    // check and excludes spectators.
    if explorer.is_none() && !is_spectator(region, id) {
        crate::stats::container_awards::award(region, id, pos, kind);
        // 箱子（含陷阱箱、铜箱）、木桶、末影箱、潜影盒的 `useWithoutItem` 在 `awardStat`
        // 之后 `PiglinAi.angerNearbyPiglins(level, player, true)`。
        // Chests (trapped and copper included), barrels, ender chests and shulker boxes
        // call `PiglinAi.angerNearbyPiglins(level, player, true)` after `awardStat`.
        if matches!(
            kind,
            ContainerKind::Chest
                | ContainerKind::Barrel
                | ContainerKind::EnderChest
                | ContainerKind::ShulkerBox
        ) {
            let (mut level, ticks) = region.entity_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            mc_bamboo_blocks::entity::mob::piglin_ai::anger_nearby_piglins(&mut world, id.0, true);
        }
    }
    // 潜影盒先看头顶有没有空，锁在菜单创建时才查。末影箱不是 `BaseContainerBlockEntity`。
    // 打得开才收起讲台。
    //
    // A shulker checks the space above first. The lock is checked when the menu is created.
    // An ender chest is not a `BaseContainerBlockEntity`. The lectern closes only when this
    // menu will actually open.
    // 官方 `RandomizableContainerBlockEntity.canOpen`：还有战利品表时旁观者打不开（双箱任一半
    // 有表也不行，`ChestBlock` 的合并菜单两半都要 `canOpen`）。末影箱没有战利品表。
    // Vanilla `RandomizableContainerBlockEntity.canOpen`: a spectator cannot open while a loot
    // table is pending (nor a double chest with one on either half, as `ChestBlock`'s combined
    // menu needs `canOpen` on both). Ender chests have no loot table.
    if is_spectator(region, id)
        && target.positions().iter().any(|pos| {
            region
                .containers
                .get(pos)
                .is_some_and(|entry| entry.loot_table.is_some())
        })
    {
        spectator_cant_open(region, id);
        return true;
    }
    if locked_message(region, id, &target, title) {
        return false;
    }
    if explorer.is_none()
        && region.hook_mask & (1 << mc_bamboo_plugin::abi::CONTAINER_OPEN) != 0
        && ask_open(
            region,
            id,
            menu_type,
            crate::plugin::Place::Block(match target {
                Target::Double { first, .. } => first,
                _ => pos,
            }),
        )
    {
        return false;
    }
    // 官方 `RandomizableContainerBlockEntity.createMenu`：`canOpen` 过了之后，
    // 非旁观者打开时把这一格（双箱的两半）的战利品表解包。
    // Vanilla `createMenu`: after `canOpen`, a non-spectator unpacks the table of
    // this cell, or of both halves of a double chest.
    if !is_spectator(region, id) && !matches!(target, Target::EnderChest(_)) {
        if explorer.is_none()
            && crate::exploration_map::chest::defer(region, id, pos, target.positions())
        {
            return true;
        }
        for menu_pos in target.positions() {
            crate::container_loot::unpack_at_for_player(region, menu_pos, Some(id), explorer);
        }
    }
    crate::lectern::close_for_other_menu(region, id);
    if region.menus.contains_key(&id) {
        close_menu(region, id);
    }
    let container_id = {
        let Some(player) = region.players.get_mut(&id) else {
            return false;
        };
        player.container_counter = player.container_counter % 100 + 1;
        player.container_counter
    };
    let menu = Menu::new(container_id, kind, target, container_size);
    if kind == ContainerKind::EnderChest
        && let Some(player) = region.players.get_mut(&id)
    {
        player.ender_chest.active = Some(pos);
    }
    region.menus.insert(id, menu);
    // 官方每个容器的 `startOpen` 都先看 `isSpectator`：旁观者打开不计数，盖子不动也不响。
    if !opens_quietly(region, id) {
        let positions = region.menus[&id].target.positions();
        for target_pos in positions {
            container::start_open(region, id, target_pos, kind);
        }
    }
    let title = menu_title(region, &region.menus[&id].target, title);
    region.links.send(
        id,
        &OpenScreen {
            container_id,
            menu_type,
            title: &title,
        },
    );
    let Some(mut menu) = region.menus.remove(&id) else {
        return false;
    };
    broadcast_full_state(region, id, &mut menu);
    region.menus.insert(id, menu);
    true
}

/// `AbstractChestBoat` / `MinecartChest` / `MinecartHopper` 的
/// `interactWithContainerVehicle` → `Player.openMenu`：打开运输船 / 运输矿车的
/// 27 格菜单（漏斗矿车是 5 格）。旁观者不走这里（见 [`open_entity_container_as_spectator`]）；
/// 打开前按官方 `unpackChestVehicleLootTable(player)` 带玩家和幸运值解包战利品表。
///
/// `AbstractChestBoat` / `MinecartChest` / `MinecartHopper`'s
/// `interactWithContainerVehicle` → `Player.openMenu`: open the chest boat /
/// chest cart 27-slot menu (5 slots for a hopper cart). Spectators do not come here (see
/// [`open_entity_container_as_spectator`]); the loot table is unpacked with the player
/// before opening.
pub(crate) fn open_entity_container(region: &mut Region, id: PlayerId, entity: i32) -> bool {
    if is_spectator(region, id) {
        return false;
    }
    open_entity_menu(region, id, entity, false)
}

/// 官方 `Player.interactOn` 的旁观者分支：实体是 `MenuProvider`（运输船、运输矿车、漏斗矿车）
/// 就 `openMenu`。`createMenu` 在还有战利品表时对旁观者返回 null，这时 `ServerPlayer.openMenu`
/// 发红字的 `container.spectatorCantOpen`；否则照常打开，但不解包、不发 `CONTAINER_OPEN`、
/// 不激怒猪灵（那些在 `interact` 里，旁观者不走）。
///
/// The spectator branch of vanilla `Player.interactOn`: an entity that is a `MenuProvider`
/// (chest boat, chest minecart, hopper minecart) gets `openMenu`. `createMenu` returns null
/// for a spectator while a loot table is pending, and `ServerPlayer.openMenu` then sends the
/// red `container.spectatorCantOpen`; otherwise the menu opens as usual, without unpacking,
/// `CONTAINER_OPEN` or piglin anger (those live in `interact`, which spectators skip).
pub(crate) fn open_entity_container_as_spectator(
    region: &mut Region,
    id: PlayerId,
    entity: i32,
) -> bool {
    open_entity_menu(region, id, entity, true)
}

fn open_entity_menu(region: &mut Region, id: PlayerId, entity: i32, spectator: bool) -> bool {
    let container = region.entities.public_at(entity).and_then(|public| {
        if public.removed {
            return None;
        }
        let kind = match &public.kind {
            mc_bamboo_blocks::entity::KindPublic::Boat(data)
                if mc_bamboo_blocks::entity::boat::is_chest(data.entity_type) =>
            {
                ContainerKind::Chest
            }
            mc_bamboo_blocks::entity::KindPublic::Minecart(cart) => {
                use mc_bamboo_blocks::entity::minecart::MinecartKind;
                match MinecartKind::from_entity_type(cart.entity_type) {
                    Some(MinecartKind::Chest) => ContainerKind::Chest,
                    Some(MinecartKind::Hopper) => ContainerKind::Hopper,
                    _ => return None,
                }
            }
            _ => return None,
        };
        let title = crate::vehicle_display_name::of(&region.global.scoreboard, public)?;
        Some((kind, title, public.position))
    });
    let Some((kind, title, position)) = container else {
        return false;
    };
    if !region.players.contains_key(&id) {
        return false;
    }
    if spectator
        && region
            .entities
            .with_mut(entity, |e| match &e.kind {
                mc_bamboo_blocks::entity::EntityKind::Boat(boat) => boat
                    .chest
                    .as_ref()
                    .is_some_and(|chest| chest.loot_table.is_some()),
                mc_bamboo_blocks::entity::EntityKind::Minecart(cart) => cart.loot_table.is_some(),
                _ => false,
            })
            .unwrap_or(false)
    {
        spectator_cant_open(region, id);
        return true;
    }
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::CONTAINER_OPEN) != 0
        && ask_open(
            region,
            id,
            kind.menu_type(),
            crate::plugin::Place::Entity(entity),
        )
    {
        return false;
    }
    // `unpackLootTable(player)`：`THIS_ENTITY` 与 `getLuck()` 都来自打开菜单的玩家。
    let (view, luck) = {
        let Some(player) = region.players.get(&id) else {
            return false;
        };
        (
            crate::interaction::level::player_loot_view(region, player),
            player
                .attributes
                .value(mc_bamboo_data::registries::attribute::LUCK) as f32,
        )
    };
    if !spectator {
        crate::container_loot::unpack_entity_container_for_player(region, entity, id, view, luck);
    }
    if region.menus.contains_key(&id) {
        close_menu(region, id);
    }
    let container_id = {
        let Some(player) = region.players.get_mut(&id) else {
            return false;
        };
        player.container_counter = player.container_counter % 100 + 1;
        player.container_counter
    };
    region.menus.insert(
        id,
        Menu::entity_container_menu(container_id, kind, entity, position),
    );
    region.links.send(
        id,
        &OpenScreen {
            container_id,
            menu_type: kind.menu_type(),
            title: &title,
        },
    );
    let Some(mut menu) = region.menus.remove(&id) else {
        return false;
    };
    broadcast_full_state(region, id, &mut menu);
    region.menus.insert(id, menu);
    // `AbstractChestBoat.interact` / `openCustomInventoryScreen`、`MinecartChest.interact`：开了
    // 菜单之后从玩家发 `CONTAINER_OPEN`，再 `PiglinAi.angerNearbyPiglins(level, player, true)`。
    // 漏斗矿车只走 `interactWithContainerVehicle`（只开菜单），两样都没有。
    // `AbstractChestBoat.interact` / `openCustomInventoryScreen` and `MinecartChest.interact`
    // post `CONTAINER_OPEN` from the player after opening, then anger nearby piglins. A hopper
    // cart only runs `interactWithContainerVehicle`, which just opens the menu.
    if kind == ContainerKind::Chest && !spectator {
        vehicle_container_event(
            region,
            id,
            entity,
            None,
            mc_bamboo_blocks::game_event::GameEvent::ContainerOpen,
        );
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        mc_bamboo_blocks::entity::mob::piglin_ai::anger_nearby_piglins(&mut world, id.0, true);
    }
    true
}

/// 开官方菜单之前问 `ContainerOpen`，编号报接下来会用的那个。
/// Ask `ContainerOpen` before a vanilla menu, naming the id it is about to get.
pub(crate) fn ask_open(
    region: &mut Region,
    id: PlayerId,
    menu_type: i32,
    place: crate::plugin::Place,
) -> bool {
    let next = region
        .players
        .get(&id)
        .map_or(0, |player| player.container_counter % 100 + 1);
    crate::plugin::container_open(region, id, menu_type, next, place)
}

/// 官方 `ServerPlayer.openMenu` 里 `createMenu` 返回 null 的那一支：先关掉当前菜单、推进
/// 容器编号，旁观者再收到红字的 `container.spectatorCantOpen`（快捷栏上方）。
///
/// The branch of vanilla `ServerPlayer.openMenu` where `createMenu` returns null: close the
/// current menu and advance the container counter, then a spectator gets the red
/// `container.spectatorCantOpen` above the hotbar.
fn spectator_cant_open(region: &mut Region, id: PlayerId) {
    crate::lectern::close_for_other_menu(region, id);
    if region.menus.contains_key(&id) {
        close_menu(region, id);
    }
    if let Some(player) = region.players.get_mut(&id) {
        player.container_counter = player.container_counter % 100 + 1;
    }
    let content = Component::translate("container.spectatorCantOpen", [])
        .color(mc_bamboo_protocol::text::Color::Red);
    crate::chat::send_system_message(region, id, &content, true);
}

/// 箱船、运输矿车的容器事件：`Entity.gameEvent(event, player)` 和 `stopOpen` 都在载具自己的
/// 位置、以玩家为来源发。载具已经离表时（被打掉、被清除）官方的 `position()` 是它最后的位置，
/// 用调用方给的 `last_seen`；两样都没有就不发。
///
/// A chest boat or chest cart container event: both `Entity.gameEvent(event, player)` and
/// `stopOpen` post at the vehicle's own position with the player as the source. For a vehicle
/// already gone from the table (broken, discarded) vanilla's `position()` is its last position,
/// for which the caller's `last_seen` stands in; with neither nothing is posted.
fn vehicle_container_event(
    region: &mut Region,
    id: PlayerId,
    entity: i32,
    last_seen: Option<Vec3>,
    event: mc_bamboo_blocks::game_event::GameEvent,
) {
    let Some(at) = region
        .entities
        .public_at(entity)
        .map(|public| public.position)
        .or(last_seen)
    else {
        return;
    };
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.game_event_with_entity(event, at, Some(id.0), None);
        world.into_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
}

/// 锁住了就照官方 `BaseContainerBlockEntity.sendChestLockedNotifications` 发
/// `container.isLocked`（快捷栏上方），再在容器中心（双箱是两半的中点）以无来源的
/// `playSound` 播 `block.chest.locked`，菜单不开。旁观者和末影箱不查锁。
///
/// A lock follows vanilla `BaseContainerBlockEntity.sendChestLockedNotifications`: the
/// `container.isLocked` overlay, then `block.chest.locked` played with no source at the
/// container's centre (the midpoint of both halves of a double chest); no menu opens.
/// Spectators and ender chests skip the check.
pub(super) fn locked_message(
    region: &mut Region,
    id: PlayerId,
    target: &Target,
    title: &str,
) -> bool {
    if is_spectator(region, id) || matches!(target, Target::EnderChest(_)) {
        return false;
    }
    let held = region
        .players
        .get(&id)
        .map(|player| player.inventory.held(Hand::Main).clone())
        .unwrap_or_else(ItemStack::empty);
    let blocked = target
        .positions()
        .iter()
        .any(|pos| !lock::unlocks(region, *pos, &held));
    if !blocked {
        return false;
    }
    let name = menu_title(region, target, title);
    let content = Component::translate("container.isLocked", [name.into()]);
    // 官方 `sendOverlayMessage` → `sendSystemMessage(message, true)`，overlay 恒发。
    //
    // Official `sendOverlayMessage` → `sendSystemMessage(message, true)`; overlay always arrives.
    crate::chat::send_system_message(region, id, &content, true);
    let positions = target.positions();
    let count = positions.len().max(1) as f64;
    let (x, y, z) = positions.iter().fold((0.0, 0.0, 0.0), |(x, y, z), pos| {
        (
            x + f64::from(pos.x) + 0.5,
            y + f64::from(pos.y) + 0.5,
            z + f64::from(pos.z) + 0.5,
        )
    });
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.play_sound(
            Vec3::new(x / count, y / count, z / count),
            mc_bamboo_data::sounds::sound_event("minecraft:block.chest.locked"),
            mc_bamboo_data::sounds::BLOCKS,
            1.0,
            1.0,
            false,
        );
        world.into_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
    true
}

/// 官方 `ContainerUser.getLivingEntity().isSpectator()`。
fn is_spectator(region: &Region, id: PlayerId) -> bool {
    region
        .players
        .get(&id)
        .is_some_and(|player| player.game_mode == GameMode::Spectator)
}

/// 盖子不动也不响：旁观者，或者身体隐掉了的人。
/// The lid neither moves nor sounds: a spectator, or someone whose body is hidden.
fn opens_quietly(region: &Region, id: PlayerId) -> bool {
    let quiet = region.players.get(&id).is_some_and(|player| player.quiet());
    quiet || is_spectator(region, id)
}

/// 开着箱子时身体隐掉或者回来：人数跟着减一或者加一，不然关上时就对不上了。
/// His body hides or returns while a chest is open: the count follows, or closing would be off.
pub(crate) fn recount_lids(region: &mut Region, id: PlayerId, opened: bool) {
    let Some(menu) = region.menus.get(&id) else {
        return;
    };
    if menu.merchant.is_some() || menu.station.is_some() || is_spectator(region, id) {
        return;
    }
    let kind = menu.kind;
    for pos in menu.target.positions() {
        if opened {
            container::start_open(region, id, pos, kind);
        } else {
            container::stop_open(region, id, pos, kind);
        }
    }
}

/// 菜单的标题，官方 `Nameable.getDisplayName`：方块实体有自定义名就用它。
///
/// 双箱看官方 `ChestBlock.MENU_PROVIDER_COMBINER`：先看主箱，再看另一半，都没有才用默认标题。
pub(super) fn menu_title(region: &Region, target: &Target, default: &str) -> Component {
    for pos in target.positions() {
        if let Some(name) = block_items::custom_name(region, pos) {
            return name.clone();
        }
    }
    Component::translate(default, [])
}

/// 这个容器打开后是什么形状。返回 `None` 时官方也不会打开菜单。
fn menu_shape(
    region: &mut Region,
    pos: BlockPos,
    kind: ContainerKind,
) -> Option<(Target, usize, i32, &'static str)> {
    Some(match kind {
        ContainerKind::Chest => match container::chest_shape(&region.chunks, &region.entities, pos)
        {
            Err(()) => return None,
            Ok(None) => (
                Target::Single(pos),
                kind.slots(),
                kind.menu_type(),
                kind.title(),
            ),
            Ok(Some(chest)) => (
                Target::Double {
                    first: chest.first,
                    second: chest.second,
                },
                DOUBLE_CHEST_ROWS * 9,
                menu::GENERIC_9X6,
                DOUBLE_CHEST_TITLE,
            ),
        },
        ContainerKind::EnderChest => {
            if container::blocked(&region.chunks, pos) {
                return None;
            }
            // 末影箱的 27 格在玩家身上，方块实体自己一格也没有。
            (Target::EnderChest(pos), 27, kind.menu_type(), kind.title())
        }
        ContainerKind::ShulkerBox => {
            if !container::can_open_shulker(region, pos) {
                return None;
            }
            (
                Target::Single(pos),
                kind.slots(),
                kind.menu_type(),
                kind.title(),
            )
        }
        // 雕纹书架、唱片机、陶罐和架子官方没有菜单。合成器由 `open_block` 转到工作台那套。
        //
        // Chiseled bookshelves, jukeboxes, pots and shelves have no vanilla menu. `open_block`
        // sends a crafter to the workstation path.
        ContainerKind::ChiseledBookshelf
        | ContainerKind::Jukebox
        | ContainerKind::DecoratedPot
        | ContainerKind::Crafter
        | ContainerKind::Shelf => return None,
        _ => (
            Target::Single(pos),
            kind.slots(),
            kind.menu_type(),
            kind.title(),
        ),
    })
}

/// 服务端主动关掉菜单：先发 `container_close`，再按官方 `removed` 的顺序收尾。
pub(crate) fn close_menu(region: &mut Region, id: PlayerId) {
    let Some(mut menu) = region.menus.remove(&id) else {
        return;
    };
    region.links.send(
        id,
        &ContainerClose {
            container_id: menu.container_id,
        },
    );
    finish_menu(region, id, &mut menu, GiveBack::Inventory);
}

/// 这一格的方块实体被换掉了：关掉开着它的菜单。
///
/// The block entity in this cell was replaced: close the menus open on it.
pub(crate) fn block_entity_removed(region: &mut Region, pos: BlockPos) {
    if region.menus.is_empty() {
        return;
    }
    let ids: Vec<PlayerId> = region
        .menus
        .iter()
        .filter(|(_, menu)| match &menu.station {
            Some(station) => station.backed_by(pos),
            None => menu.target.contains(pos),
        })
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        close_menu(region, id);
    }
}

/// 关掉方块实体刚被换掉的菜单，讲台也算。官方的 `stillValid` 认方块实体对象，同一刻里又放回
/// 同一种方块也照样失效；所以记在换掉的时候，不能等到下一次检查再看方块。
///
/// Close the menus whose block entity was just replaced, lecterns included. Vanilla's
/// `stillValid` checks the block entity object and fails even when the same block is back within
/// the tick, so this is noted at the replacement rather than read off the block later.
pub(crate) fn close_replaced(region: &mut Region) {
    if region.block_changes.replaced.is_empty() {
        return;
    }
    for pos in std::mem::take(&mut region.block_changes.replaced) {
        block_entity_removed(region, pos);
        crate::lectern::block_entity_removed(region, pos);
    }
}

/// 客户端自己关掉了菜单。官方不看 `container_id`，也不回包。
///
/// 官方 `doCloseContainer` 调的是 `containerMenu.removed`：没开别的菜单时关的就是物品栏
/// 菜单，`InventoryMenu.removed` 把光标上的东西和 2×2 合成格里的材料放回物品栏。
///
/// The client closed its menu. Vanilla `doCloseContainer` calls `containerMenu.removed`;
/// with no other menu open that is the inventory menu, whose `removed` puts the carried
/// stack and the 2×2 crafting ingredients back into the inventory.
pub(crate) fn on_close_request(region: &mut Region, id: PlayerId) {
    let Some(mut menu) = region.menus.remove(&id) else {
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::CONTAINER_CLOSE) != 0
            && !crate::lectern::menu_open(region, id)
        {
            crate::plugin::container_close(region, id, 0, crate::plugin::Place::Nowhere);
        }
        station::return_player_grid(region, id, GiveBack::Inventory);
        return;
    };
    menu.close_because(mc_bamboo_plugin::abi::CLOSED_BY_PLAYER);
    finish_menu(region, id, &mut menu, GiveBack::Inventory);
}

/// 跨岛时被强制清场：玩家还在世界里，只是菜单留不住。和够不着时服务端关菜单一样，
/// 东西放回物品栏，放不下的才丢在地上。
///
/// A forced clear while crossing islands: the player stays in the world and only the
/// menu cannot be kept. As when the server closes an out-of-reach menu, the stacks go
/// back into the inventory and only what does not fit is dropped.
pub(crate) fn on_leave(region: &mut Region, id: PlayerId) {
    if virtual_chest::plugin_menu(region, id) {
        window::because(region, id, mc_bamboo_plugin::abi::CLOSED_GONE);
        close_menu(region, id);
    }
    if let Some(mut menu) = region.menus.remove(&id) {
        finish_menu(region, id, &mut menu, GiveBack::Inventory);
    }
    station::return_player_grid(region, id, GiveBack::Inventory);
}

/// 同 [`on_leave`]，客户端也收到关窗：他人已经在别的岛上，不等他自己关。
///
/// Like [`on_leave`], telling the client too: the player already stands on another island and
/// nobody waits for them to close it.
pub(crate) fn close_for_crossing(region: &mut Region, id: PlayerId) {
    if virtual_chest::plugin_menu(region, id) {
        window::because(region, id, mc_bamboo_plugin::abi::CLOSED_GONE);
    }
    close_menu(region, id);
    station::return_player_grid(region, id, GiveBack::Inventory);
}

/// 玩家实体被移除：断线，或者死后重生时旧实体被换掉。官方 `Player.remove`：先
/// `inventoryMenu.removed`，开着别的菜单再 `doCloseContainer` → `containerMenu.removed`。
/// 这时 `dropOrPlaceInInventory` 看到玩家已移除（或已断开），光标、合成格、工作台输入格和
/// 交易付款格里的东西都走 `player.drop(stack, false)` 掉在玩家所在的地方。
///
/// 断线时官方先存玩家档再移除。这里在存档之前调：这些东西本来就不在 `Inventory` 里，
/// 存档里没有它们，先丢后存和先存后丢写出来的档一样。
///
/// The player entity is removed: a disconnect, or the old entity being replaced at
/// respawn after a death. Official `Player.remove` runs `inventoryMenu.removed`, then
/// `doCloseContainer` → `containerMenu.removed` when another menu is open. By then
/// `dropOrPlaceInInventory` sees a removed (or disconnected) player, so the carried
/// stack, the crafting grid, workstation inputs and trade payment all go through
/// `player.drop(stack, false)` and land where the player is.
///
/// On a disconnect vanilla saves the player before removing it. This runs before the
/// save: none of these stacks are part of `Inventory`, so they are not in the save
/// and dropping first or saving first writes the same file.
pub(crate) fn on_removed(region: &mut Region, id: PlayerId) {
    station::return_player_grid(region, id, GiveBack::Ground);
    if let Some(mut menu) = region.menus.remove(&id) {
        menu.close_because(mc_bamboo_plugin::abi::CLOSED_GONE);
        finish_menu(region, id, &mut menu, GiveBack::Ground);
    }
}

/// 菜单没了以后里面的东西去哪，官方 `AbstractContainerMenu.dropOrPlaceInInventory`。
///
/// Where a menu's stacks go once it is gone, official
/// `AbstractContainerMenu.dropOrPlaceInInventory`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GiveBack {
    /// 玩家还在：`placeItemBackInInventory`。
    ///
    /// The player is still there: `placeItemBackInInventory`.
    Inventory,
    /// 玩家已移除或已断开：`player.drop(stack, false)`。
    ///
    /// The player is removed or disconnected: `player.drop(stack, false)`.
    Ground,
}

pub(crate) fn give_back(region: &mut Region, id: PlayerId, stack: ItemStack, how: GiveBack) {
    match how {
        GiveBack::Inventory => place_item_back_in_inventory(region, id, stack),
        GiveBack::Ground => crate::drops::spawn_throw(region, id, stack),
    }
}

/// 切石机选结果。官方 `handleContainerButtonClick`。
pub(crate) fn on_button(region: &mut Region, id: PlayerId, container_id: i32, button: i32) {
    station::on_button(region, id, container_id, button);
}

/// 铁砧改名。官方 `handleRenameItem` 只认当前打开的 `AnvilMenu`。
pub(crate) fn on_rename(region: &mut Region, id: PlayerId, name: &str) {
    if window::rename(region, id, name) {
        return;
    }
    station::on_rename(region, id, name);
}

/// 合成器菜单切换禁用槽。官方 `handleContainerSlotStateChanged`。
/// `ServerboundSelectTradePacket`。
pub(crate) fn on_select_trade(region: &mut Region, id: PlayerId, slot: i32) {
    crate::merchant::on_select_trade(region, id, slot);
}

/// `ServerboundSelectBundleItemPacket`：官方
/// `AbstractContainerMenu.setSelectedBundleItemIndex(slotId, selectedItemIndex)`。
///
/// 只认当前菜单里的合法槽位下标；切完和官方一样不改 `state_id`，
/// 但容器 / 物品栏里那堆收纳袋的本地状态要写回去。
/// 官方 `handlePlaceRecipe`：配方书里点了一个配方。旁观者、容器 ID 对不上、菜单失效、显示 ID
/// 找不到、玩家没学过这个配方、配方放不下，都什么也不做；当前菜单是 2×2、工作台或熔炉时摆料，
/// 材料不够回 `place_ghost_recipe`。
///
/// Official `handlePlaceRecipe`: a recipe was clicked in the recipe book. Spectators, a
/// mismatched container id, an invalid menu, an unknown display id, a recipe the player
/// does not know or one that cannot be placed do nothing; on the 2×2, a crafting table or
/// a furnace the recipe is placed, with `place_ghost_recipe` when ingredients are missing.
pub(crate) fn on_place_recipe(
    region: &mut Region,
    id: PlayerId,
    container_id: i32,
    display: i32,
    use_max_items: bool,
) {
    // 讲台开着时当前菜单是讲台，不是配方书菜单。
    // With a lectern open the current menu is the lectern, not a recipe book menu.
    if is_spectator(region, id) || crate::lectern::menu_open(region, id) {
        return;
    }
    let open = region.menus.get(&id);
    if open.map_or(0, |menu| menu.container_id) != container_id {
        return;
    }
    if let Some(menu) = open
        && !still_valid(region, id, menu)
    {
        debug!(
            player = id.0,
            "ignoring place_recipe on a menu that is no longer valid"
        );
        return;
    }
    let source = region.global.data.recipe_source();
    let Some(entry) = source.displays().entry(display) else {
        return;
    };
    let known = region
        .players
        .get(&id)
        .is_some_and(|player| player.recipe_book.known().contains(entry.recipe));
    let Some(recipe) = source.manager().all().get(entry.recipe) else {
        return;
    };
    if !known || mc_bamboo_recipes::placement(recipe).is_impossible_to_place() {
        return;
    }
    let in_menu = open.is_some();
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::RECIPE_BOOK_CLICK) != 0
        && open.is_none_or(|menu| {
            menu.station
                .as_ref()
                .is_some_and(|station| station.is_recipe_book_menu())
        })
        && crate::plugin::recipe_book_click(
            region,
            id,
            container_id,
            display,
            recipe.id,
            use_max_items,
        )
    {
        resend_current_menu(region, id);
        return;
    }
    if in_menu {
        station::place_in_menu(region, id, recipe, entry.display_bytes(), use_max_items);
    } else {
        station::place_in_inventory(region, id, recipe, entry.display_bytes(), use_max_items);
    }
}

pub(crate) fn on_select_bundle_item(region: &mut Region, id: PlayerId, slot: i32, index: i32) {
    if virtual_chest::active(region, id) {
        return;
    }
    let Ok(slot) = usize::try_from(slot) else {
        return;
    };
    let Some(menu) = region.menus.get(&id) else {
        return;
    };
    if slot >= menu.slots_len() {
        return;
    }
    if slot < menu.container_size && matches!(menu.target, Target::Window(_)) {
        if let Some(menu) = region.menus.get_mut(&id) {
            window::select_bundle_item(menu, slot, index);
        }
        return;
    }
    let mut slots = raw_container_slots(region, id, menu);
    slots.resize(menu.slots_len(), ItemStack::empty());
    let mut changed = false;
    if slot < menu.container_size {
        if let Some(stack) = slots.get_mut(slot) {
            bundle_component::toggle_selected(stack, index);
            changed = true;
        }
    } else {
        let inv_slot = slot - menu.container_size + INVENTORY_MENU_START;
        if let Some(player) = region.players.get_mut(&id)
            && let Some(stack) = player.inventory.slots.get_mut(inv_slot)
        {
            bundle_component::toggle_selected(stack, index);
            changed = true;
        }
        // 玩家物品栏的 36 格要补进容器格后面才能整体写回。
        if let Some(player) = region.players.get(&id) {
            slots.extend_from_slice(&player.inventory.slots[INVENTORY_MENU_START..OFF_HAND]);
        }
    }
    if !changed {
        return;
    }
    let size = region.menus.get(&id).map(|menu| menu.container_size);
    let Some(size) = size else {
        return;
    };
    let ender = region
        .menus
        .get(&id)
        .is_some_and(|menu| matches!(menu.target, Target::EnderChest(_)));
    if ender {
        if let Some(player) = region.players.get_mut(&id) {
            player.ender_chest.slots.clone_from_slice(&slots[..size]);
        }
    } else if let Some(menu) = region.menus.remove(&id) {
        write_back_containers(region, &menu, &slots);
        region.menus.insert(id, menu);
    }
}

/// `ServerboundSetBeaconPacket`：选择信标主/副效果并消耗付款槽。
pub(crate) fn on_set_beacon(
    region: &mut Region,
    id: PlayerId,
    primary: Option<i32>,
    secondary: Option<i32>,
) {
    station::on_set_beacon(region, id, primary, secondary);
}

pub(crate) fn on_slot_state_changed(
    region: &mut Region,
    id: PlayerId,
    container_id: i32,
    slot_id: i32,
    new_state: bool,
) {
    station::on_slot_state_changed(region, id, container_id, slot_id, new_state);
}

/// 官方 `AbstractContainerMenu.removed` 加子类的 `stopOpen`。
fn finish_menu(region: &mut Region, id: PlayerId, menu: &mut Menu, how: GiveBack) {
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::CONTAINER_CLOSE) != 0 {
        crate::plugin::container_close(region, id, menu.container_id, menu.place());
    }
    if menu.target.opener().is_some() {
        window::finish(region, id, menu, how);
        return;
    }

    if let Some(state) = menu.merchant.take() {
        let carried = std::mem::take(&mut menu.carried);
        // `MerchantMenu.removed`：先 `super.removed`（光标），再两个付款格。
        // `MerchantMenu.removed`: `super.removed` (the cursor) first, then both payment slots.
        for stack in [carried].into_iter().chain(state.payment) {
            give_back(region, id, stack, how);
        }
        // `MerchantMenu.removed` → `stopTrading()`：菜单关了就不再算交易中，降频豁免随之解除。
        region.entities.with_mut(state.villager, |entity| {
            if let mc_bamboo_blocks::entity::EntityKind::Mob(mob) = &mut entity.kind {
                mob.villager.stop_trading();
            }
        });
        return;
    }
    if menu.station.is_some() {
        station::finish(region, id, menu, how);
        return;
    }
    let carried = std::mem::take(&mut menu.carried);
    give_back(region, id, carried, how);
    // `stopOpen` 看的是关菜单这一刻的游戏模式，和官方一样不管打开时是什么模式。
    if !opens_quietly(region, id) {
        for pos in menu.target.positions() {
            container::stop_open(region, id, pos, menu.kind);
        }
    }
    // `ChestMenu.removed` → `AbstractChestBoat.stopOpen` / `MinecartChest.stopOpen`：不看旁观，
    // 在载具位置从玩家发 `CONTAINER_CLOSE`。载具已经离表（`stillValid` 因 `isRemoved` 失效）时
    // 照样发，位置是它最后的 `position()`。漏斗矿车没有。
    // `ChestMenu.removed` → the chest boat / chest cart `stopOpen` posts `CONTAINER_CLOSE` from
    // the player at the vehicle, spectator or not, even once the vehicle is removed (which is
    // what failed `stillValid`), at its last `position()`. A hopper cart posts nothing.
    if let Some(entity) = menu.target.entity_container()
        && menu.kind == ContainerKind::Chest
    {
        vehicle_container_event(
            region,
            id,
            entity,
            menu.vehicle_position,
            mc_bamboo_blocks::game_event::GameEvent::ContainerClose,
        );
    }
    if matches!(menu.target, Target::EnderChest(_))
        && let Some(player) = region.players.get_mut(&id)
    {
        player.ender_chest.active = None;
    }
}

/// 官方 `Inventory.placeItemBackInInventory`。放不下的生成物品实体。
///
/// Vanilla `Inventory.placeItemBackInInventory`. What does not fit becomes an item entity.
fn place_item_back_in_inventory(region: &mut Region, id: PlayerId, mut stack: ItemStack) {
    if stack.is_empty() {
        return;
    }
    let mut updates: Vec<(i32, ItemStack)> = Vec::new();
    let leftover = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        while !stack.is_empty() {
            let slot = remaining_space_slot(&player.inventory, &stack)
                .or_else(|| free_slot(&player.inventory));
            let Some(slot) = slot else {
                debug!(
                    player = id.0,
                    item = stack.item,
                    "dropping the carried stack: there is no inventory space"
                );
                break;
            };
            let existing = &mut player.inventory.slots[slot];
            // 空格按进来的物品算上限，非空的格子按格子里物品的上限算。
            let max = if existing.is_empty() {
                item_max(&stack)
            } else {
                stack_limit(existing)
            };
            let to_add = (max - existing.count).min(stack.count);
            if to_add <= 0 {
                break;
            }
            if existing.is_empty() {
                *existing = copy_with_count(&stack, 0);
            }
            existing.count += to_add;
            stack.count -= to_add;
            if let Some(index) = official_index(slot) {
                updates.push((index, existing.clone()));
            }
        }
        stack
    };
    if !leftover.is_empty() {
        crate::drops::spawn_throw(region, id, leftover);
    }
    for (slot, stack) in updates {
        region.links.send(
            id,
            &SetPlayerInventory {
                slot,
                stack: &stack,
            },
        );
    }
}

/// 物品栏里还有余量放这种物品的第一个槽，顺序照官方 `getSlotWithRemainingSpace`。
fn remaining_space_slot(inventory: &Inventory, incoming: &ItemStack) -> Option<usize> {
    let selected = HOTBAR_START + usize::from(inventory.selected);
    std::iter::once(selected)
        .chain(std::iter::once(OFF_HAND))
        .chain((0..PLAYER_SLOTS).map(menu_slot))
        .find(|&slot| has_remaining_space(&inventory.slots[slot], incoming))
}

fn has_remaining_space(slot_stack: &ItemStack, incoming: &ItemStack) -> bool {
    !slot_stack.is_empty()
        && is_same_item_same_components(incoming, slot_stack)
        && is_stackable(slot_stack)
        && slot_stack.count < stack_limit(slot_stack)
}

/// 官方 `getFreeSlot`，只找快捷栏和背包。
fn free_slot(inventory: &Inventory) -> Option<usize> {
    (0..PLAYER_SLOTS)
        .map(menu_slot)
        .find(|&slot| inventory.slots[slot].is_empty())
}

/// 官方 `Inventory.add` 往指定槽位加东西，返回剩下的数量。
fn add_resource_to(inventory: &mut Inventory, slot: usize, stack: &ItemStack) -> i32 {
    let count = stack.count;
    if inventory.slots[slot].is_empty() {
        inventory.slots[slot] = copy_with_count(stack, 0);
    }
    let max_to_add = stack_limit(&inventory.slots[slot]) - inventory.slots[slot].count;
    let to_add = count.min(max_to_add);
    if to_add <= 0 {
        return count;
    }
    inventory.slots[slot].count += to_add;
    count - to_add
}

/// 菜单槽位换算成官方 `Inventory` 的下标，`SetPlayerInventory` 要用它。
///
/// 护甲在 `Inventory` 里是 36 到 39，顺序和菜单相反：菜单 5 是头盔，对应物品栏 39，
/// 菜单 8 是靴子，对应 36，所以是 `44 - slot`。
fn official_index(slot: usize) -> Option<i32> {
    match slot {
        5..=8 => Some(44 - slot as i32),
        9..=35 => Some(slot as i32),
        36..=44 => Some(slot as i32 - HOTBAR_START as i32),
        45 => Some(40),
        _ => None,
    }
}

/// 每个 tick：先把变化发给客户端，再关掉已经失效的菜单。官方 `ServerPlayer.tick`。
///
/// Each tick broadcasts changes, then closes a menu that is no longer valid. Vanilla
/// `ServerPlayer.tick` calls `broadcastChanges` before `stillValid`.
pub(crate) fn tick(region: &mut Region) {
    close_replaced(region);
    let ids: Vec<PlayerId> = region.menus.keys().copied().collect();
    for id in ids {
        // 工作台这一类菜单自己同步熔炉和酿造台的进度，不走箱子那套槽位广播。
        // Workstation menus sync furnace and brewing progress themselves.
        if region
            .menus
            .get(&id)
            .is_some_and(|menu| menu.station.is_some())
        {
            station::tick_menu(region, id);
            let valid = region
                .menus
                .get(&id)
                .is_some_and(|menu| still_valid(region, id, menu));
            if !valid {
                warn!(
                    player = id.0,
                    menu_target = ?region.menus.get(&id).map(|menu| &menu.target),
                    "closing a menu whose block is gone or out of reach"
                );
                close_menu(region, id);
            }
            continue;
        }
        // 官方先 `broadcastChanges`，再看 `stillValid`：失效这一刻的槽位变化也会先发出去。
        // Vanilla broadcasts before `stillValid`, so the last slot changes still go out.
        if region
            .menus
            .get(&id)
            .is_some_and(|menu| menu.merchant.is_some())
        {
            // 商人菜单的 tick 只看 `stillValid`：村民死了或走远了就关掉。
            // 补货由村民大脑（`WorkAtPoi`）触发，不在这里做。
            let valid = region
                .menus
                .get(&id)
                .is_some_and(|menu| still_valid(region, id, menu));
            if !valid {
                window::expire(region, id);
                close_menu(region, id);
            }
            continue;
        }
        let Some(mut menu) = region.menus.remove(&id) else {
            continue;
        };
        broadcast_changes(region, id, &mut menu);
        // 载具菜单记下载具这一刻的位置，载具之后离表时关菜单用（见 `Menu::vehicle_position`）。
        // A vehicle menu notes where its vehicle is now, for closing after the vehicle leaves.
        if let Target::ContainerEntity(entity) = menu.target
            && let Some(public) = region.entities.public_at(entity)
        {
            menu.vehicle_position = Some(public.position);
        }
        let valid = still_valid(region, id, &menu);
        if !valid && menu.target.opener().is_none() {
            warn!(
                player = id.0,
                menu_target = ?menu.target,
                "closing a menu whose block is gone or out of reach"
            );
        }
        region.menus.insert(id, menu);
        if !valid {
            window::expire(region, id);
            close_menu(region, id);
        }
    }
    // 没开别的菜单的玩家，当前菜单就是物品栏菜单。
    // With no other menu open, the inventory menu is the current one.
    station::broadcast_pending_inventory_slots(region);
}

/// 官方 `Container.stillValidBlockEntity` 和 `PlayerEnderChestContainer.stillValid`。
fn still_valid(region: &Region, id: PlayerId, menu: &Menu) -> bool {
    if let Some(station) = &menu.station {
        return station.still_valid(region, id);
    }
    let Some(player) = region.players.get(&id) else {
        return false;
    };
    let eye = Vec3::new(
        player.position().x,
        player.position().y + player.eye_height(),
        player.position().z,
    );
    let reach = player
        .attributes
        .value(mc_bamboo_data::registries::attribute::BLOCK_INTERACTION_RANGE);
    if menu.merchant.is_some() {
        return crate::merchant::still_valid(region, id, menu);
    }
    match menu.target {
        Target::Virtual(ref chest) => chest.valid(region, id),
        Target::Window(ref window) => window::valid(region, id, &window.opener),
        Target::Villager(_) | Target::Merchant(_) => false,
        Target::ContainerEntity(entity_id) => {
            let Some(public) = region.entities.public_at(entity_id) else {
                return false;
            };
            if public.removed
                || !matches!(
                    &public.kind,
                    mc_bamboo_blocks::entity::KindPublic::Boat(_)
                        | mc_bamboo_blocks::entity::KindPublic::Minecart(_)
                )
            {
                return false;
            }
            // `isChestVehicleStillValid`: `!isRemoved()` 且
            // `player.isWithinEntityInteractionRange(getBoundingBox(), 4.0)`。
            let range = player
                .attributes
                .value(mc_bamboo_data::registries::attribute::ENTITY_INTERACTION_RANGE)
                + CONTAINER_BUFFER;
            public.bounding_box().distance_to_sqr(eye) < range * range
        }
        Target::Single(pos) => in_reach(region, pos, menu.kind, eye, reach),
        Target::Double { first, second } => {
            in_reach(region, first, menu.kind, eye, reach)
                && in_reach(region, second, menu.kind, eye, reach)
        }
        Target::EnderChest(pos) => match player.ender_chest.active {
            // 官方的 `stillValid` 在没有打开的箱子时返回真。
            None => true,
            Some(active) => active == pos && in_reach(region, active, menu.kind, eye, reach),
        },
    }
}

/// 方块还在，并且玩家在 `blockInteractionRange + 4` 以内。官方多给的 4 格见 `CONTAINER_BUFFER`。
fn in_reach(region: &Region, pos: BlockPos, kind: ContainerKind, eye: Vec3, reach: f64) -> bool {
    if container::kind_at(region, pos) != Some(kind) {
        return false;
    }
    let range = reach + CONTAINER_BUFFER;
    let x = f64::from(pos.x);
    let y = f64::from(pos.y);
    let z = f64::from(pos.z);
    Aabb::new(x, y, z, x + 1.0, y + 1.0, z + 1.0).distance_to_sqr(eye) < range * range
}

/// 玩家当前打开的是不是真实世界里需要读写地图数据的菜单（制图台或 3×3 工作台，容器 ID 匹配）。
///
/// Whether the player currently has an open in-world cartography or crafting
/// table menu matching `container_id`.
pub(crate) fn is_map_menu_open(region: &Region, id: PlayerId, container_id: i32) -> bool {
    region.menus.get(&id).is_some_and(|menu| {
        menu.container_id == container_id
            && menu
                .station
                .as_ref()
                .is_some_and(|station| station.is_in_world_map_menu())
    })
}

/// 商人菜单点击先进专门的路径：结果格完成交易，别的格走通用点击。
pub(crate) fn on_click(region: &mut Region, id: PlayerId, packet: ClickPacket) {
    on_click_with_maps(region, None, id, packet);
}

/// 同 [`on_click`]，由主控传入权威 [`MapStore`](crate::map::MapStore) 供制图台读写与分配地图 ID。
///
/// Like [`on_click`], passing the master's authoritative `MapStore` for
/// cartography table reads and globally unique map ID allocation.
pub(crate) fn on_click_with_maps(
    region: &mut Region,
    maps: Option<&mut crate::map::MapStore>,
    id: PlayerId,
    packet: ClickPacket,
) {
    let custom = match region.menus.get(&id).map(|menu| &menu.target) {
        // Virtual clicks run on the master so their optional command can enter
        // the normal player command pipeline after the listener stack unwinds.
        Some(Target::Virtual(_)) => return,
        Some(Target::Window(_)) => true,
        _ => false,
    };
    if region.hook_mask
        & ((1 << mc_bamboo_plugin::abi::INVENTORY_CLICK)
            | (1 << mc_bamboo_plugin::abi::INVENTORY_DRAG))
        != 0
    {
        let open = |region: &Region| region.menus.get(&id).map(|menu| menu.container_id);
        let before = open(region);
        if refuse_click(region, id, &packet) {
            return;
        }
        // 回调里关掉或换掉了菜单，或者人死了，这一下就不做了：死人的背包已经掉过一次，再放进去的
        // 重生时会清掉。客户端已经照预测动过，发一遍真的。
        // The callback closed or replaced the menu, or killed the player, so the click is void: a
        // dead player's inventory has dropped already and respawning wipes whatever goes in now.
        // The client already moved items by prediction and needs the real contents.
        if open(region) != before || window::dead(region, id) {
            resend_current_menu(region, id);
            return;
        }
    }
    if custom {
        window::click(region, id, &packet);
    } else if region
        .menus
        .get(&id)
        .is_some_and(|menu| menu.merchant.is_some())
    {
        let _ = crate::merchant::on_click(region, id, packet);
    } else {
        on_click_default_with_maps(region, maps, id, packet);
    }
    // 官方 `handleContainerClick` 最后当场广播：卡顿时一刻里挤进来好几次点击，放进又拿走的
    // 也算见过。
    // Vanilla `handleContainerClick` ends by broadcasting at once: when a lagging tick takes
    // several clicks, an item put in and taken out again still counts as seen.
    crate::inventory_triggers::broadcast(region, id);
}

#[cold]
#[inline(never)]
fn refuse_click(region: &mut Region, id: PlayerId, packet: &ClickPacket) -> bool {
    if !region.players.contains_key(&id) || is_spectator(region, id) {
        return false;
    }
    if let Some(menu) = region.menus.get(&id) {
        if menu.container_id != packet.container_id
            || !still_valid(region, id, menu)
            || !menu.station.as_ref().map_or_else(
                || menu.valid_slot_index(packet.slot),
                |s| s.valid_slot(packet.slot),
            )
        {
            return false;
        }
    } else if crate::lectern::menu_open(region, id) {
        return crate::lectern::refuse_click(region, id, packet);
    } else if packet.container_id != 0 || i32::from(packet.slot) > crate::inventory::OFF_HAND as i32
    {
        return false;
    }
    let refused = region.hook_mask & (1 << mc_bamboo_plugin::abi::INVENTORY_CLICK) != 0
        && crate::plugin::inventory_click(region, id, packet);
    let drag_end = packet.input == ContainerInput::QuickCraft && packet.button & 3 == 2;
    if !refused
        && !(drag_end
            && region.hook_mask & (1 << mc_bamboo_plugin::abi::INVENTORY_DRAG) != 0
            && station::refuse_drag(region, id, packet.container_id))
    {
        return false;
    }
    if drag_end {
        station::reset_drag(region, id);
    }
    resend_current_menu(region, id);
    true
}

fn resend_current_menu(region: &mut Region, id: PlayerId) {
    if let Some(mut menu) = region.menus.remove(&id) {
        if let Some(s) = &mut menu.station {
            station::resend(region, id, s);
        } else {
            broadcast_full_state(region, id, &mut menu);
        }
        region.menus.insert(id, menu);
    } else {
        station::resend_inventory(region, id);
    }
}

/// 通用点击（箱子 / 工作站 / 商人菜单的付款格和玩家物品栏）。
pub(crate) fn on_click_default(region: &mut Region, id: PlayerId, packet: ClickPacket) {
    on_click_default_with_maps(region, None, id, packet);
}

fn on_click_default_with_maps(
    region: &mut Region,
    maps: Option<&mut crate::map::MapStore>,
    id: PlayerId,
    packet: ClickPacket,
) {
    if packet.container_id == 0 {
        // 方块菜单开着时，容器 ID 0 不是当前菜单。
        // Container id 0 is not the open menu while a block menu is up.
        if region.menus.contains_key(&id) {
            return;
        }
        station::click_inventory(region, id, packet);
        return;
    }
    if region
        .menus
        .get(&id)
        .is_some_and(|menu| menu.station.is_some())
    {
        station::click_menu_with_maps(region, maps, id, packet);
        return;
    }
    let Some(menu) = region.menus.get(&id) else {
        return;
    };
    if menu.container_id != packet.container_id {
        debug!(
            player = id.0,
            container_id = packet.container_id,
            "ignoring a click for another menu"
        );
        return;
    }
    if !still_valid(region, id, menu) {
        debug!(
            player = id.0,
            "ignoring a click on a menu that is no longer valid"
        );
        return;
    }
    if !menu.valid_slot_index(packet.slot) {
        debug!(
            player = id.0,
            slot = packet.slot,
            "ignoring a click on an unknown slot"
        );
        return;
    }
    let full_resync = packet.state_id != menu.state_id;
    let mut menu = match region.menus.remove(&id) {
        Some(menu) => menu,
        None => return,
    };
    let ender = matches!(menu.target, Target::EnderChest(_));
    let mut slots = raw_container_slots(region, id, &menu);
    let before = (region
        .extended_hooks
        .contains(mc_bamboo_plugin::abi::CONTAINER_CHANGE)
        && menu.merchant.is_none())
    .then(|| slots.clone());
    let creative = region
        .players
        .get(&id)
        .is_some_and(|player| player.game_mode == GameMode::Creative);
    let mut thrown = Vec::new();
    let mut sounds = Vec::new();
    // 商人菜单：点击逻辑拿一份交易表的副本去算（结果格、成交、售罄都看它），
    // 点完按 `uses` 的增量给村民补上每一笔成交的后果。
    // A merchant menu: the click works on a copy of the offers (result slot, trades
    // and stock all read it); afterwards each completed trade is applied to the
    // villager from the growth in `uses`.
    let mut offers = menu
        .merchant
        .as_ref()
        .and_then(|_| crate::merchant::menu_offers(region, &menu))
        .unwrap_or_default();
    let uses_before: Vec<i32> = offers.iter().map(|offer| offer.uses).collect();
    let mut answer = crate::merchant::Answer::default();
    if let Some(player) = region.players.get_mut(&id) {
        let mut apply = |menu: &mut Menu, inventory: &mut Inventory| {
            let merchant = menu.merchant.as_mut().map(|state| MerchantCtx {
                offers: &mut offers,
                selection_hint: &mut state.selection_hint,
                answer: &mut answer,
            });
            let mut ctx = Ctx {
                kind: menu.kind,
                container_size: menu.container_size,
                container: &mut slots,
                inventory,
                carried: &mut menu.carried,
                quickcraft_status: &mut menu.quickcraft_status,
                quickcraft_type: &mut menu.quickcraft_type,
                quickcraft_slots: &mut menu.quickcraft_slots,
                creative,
                thrown: &mut thrown,
                merchant,
                rules: None,
                sounds: &mut sounds,
            };
            // 结果格是按当前交易表算出来的预览；交易表可能在两次点击之间变过（补货、升级）。
            // The result slot is a preview of the current offers, which may have changed
            // between clicks (restock, level-up).
            ctx.settle_merchant();
            do_click(
                &mut ctx,
                i32::from(packet.slot),
                i32::from(packet.button),
                packet.input,
            );
        };
        let check_drops = region.hook_mask & (1 << mc_bamboo_plugin::abi::ITEM_DROP) != 0;
        let merchant = menu
            .merchant
            .as_ref()
            .filter(|_| region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_TRADE) != 0)
            .map(|state| state.villager);
        if check_drops || merchant.is_some() {
            let mut next_menu = menu.clone();
            let mut next_inventory = player.inventory.clone();
            apply(&mut next_menu, &mut next_inventory);
            if let Some(villager) = merchant
                && crate::plugin::rejects_trades(
                    &mut region.plugins,
                    region.global.time.0,
                    player,
                    villager,
                    &offers,
                    &uses_before,
                    menu.target
                        .opener()
                        .map(|opener| (opener.owner, opener.user)),
                )
            {
                broadcast_full_state(region, id, &mut menu);
                crate::merchant::send_offers(region, id, &menu);
                region.menus.insert(id, menu);
                return;
            }
            if check_drops
                && thrown.iter().any(|s| {
                    crate::plugin::drop_stack(
                        &mut region.plugins,
                        region.global.time.0,
                        player,
                        s.item,
                        s.count,
                    )
                })
            {
                broadcast_full_state(region, id, &mut menu);
                region.menus.insert(id, menu);
                return;
            }
            menu = next_menu;
            player.inventory = next_inventory;
        } else {
            apply(&mut menu, &mut player.inventory);
        }
    }
    for stack in thrown {
        crate::drops::throw_from_hand(region, id, stack);
    }
    bundle::send_sounds(region, id, &sounds);
    let trades: Vec<(usize, ItemStack)> = offers
        .iter()
        .zip(&uses_before)
        .enumerate()
        .flat_map(|(index, (offer, before))| {
            (0..offer.uses - before).map(move |_| (index, offer.result.clone()))
        })
        .collect();
    if matches!(menu.target, Target::Merchant(_)) {
        window::traded(region, id, &mut menu, offers, &trades);
    } else {
        if let Some(state) = &menu.merchant {
            crate::merchant::answer(region, state.villager, answer);
        }
        crate::merchant::complete_trades(region, id, &menu, &trades);
    }
    if ender {
        if let Some(player) = region.players.get_mut(&id) {
            player
                .ender_chest
                .slots
                .clone_from_slice(&slots[..menu.container_size]);
        }
    } else if let Some(state) = menu.merchant.as_mut() {
        if slots.len() >= 3 {
            state.payment = [slots[0].clone(), slots[1].clone()];
            state.result = slots[2].clone();
        }
    } else {
        write_back_containers(region, &menu, &slots);
    }
    let changes = before.map(|before| Changes::between(&menu, &before, &slots));
    for (slot, hash) in packet.changed_slots {
        match usize::try_from(slot) {
            Ok(index) if index < menu.slots_len() => menu.remote_slots[index].receive(hash),
            _ => debug!(
                player = id.0,
                slot, "ignoring a changed slot outside the menu"
            ),
        }
    }
    menu.remote_carried.receive(packet.carried);
    region.menus.insert(id, menu);
    if region
        .menus
        .get(&id)
        .is_some_and(|menu| menu.merchant.is_some())
    {
        broadcast_merchant_state(region, id);
    } else if full_resync {
        let Some(mut menu) = region.menus.remove(&id) else {
            return;
        };
        broadcast_full_state(region, id, &mut menu);
        region.menus.insert(id, menu);
    } else {
        let Some(mut menu) = region.menus.remove(&id) else {
            return;
        };
        broadcast_changes(region, id, &mut menu);
        region.menus.insert(id, menu);
    }
    if let Some(changes) = changes {
        changes.report(region, id);
    }
}

/// 一次点击里容器真正变了的格子，窗口和内容都落定以后再报给 `ContainerChange`。
/// Container slots a click really changed, reported to `ContainerChange` once all is settled.
struct Changes {
    container: i32,
    place: crate::plugin::Place,
    slots: Vec<(usize, [ItemStack; 2])>,
}

impl Changes {
    fn between(menu: &Menu, before: &[ItemStack], after: &[ItemStack]) -> Self {
        Self::new(menu.container_id, menu.place(), before, after)
    }

    fn new(
        container: i32,
        place: crate::plugin::Place,
        before: &[ItemStack],
        after: &[ItemStack],
    ) -> Self {
        Self {
            container,
            place,
            slots: before
                .iter()
                .zip(after)
                .enumerate()
                .filter(|(_, (old, new))| !stack_matches(old, new))
                .map(|(slot, (old, new))| (slot, [old.clone(), new.clone()]))
                .collect(),
        }
    }

    #[cold]
    #[inline(never)]
    fn report(self, region: &mut Region, id: PlayerId) {
        for (slot, stacks) in self.slots {
            crate::plugin::container_change(region, id, self.container, self.place, slot, stacks);
        }
    }
}

/// 商人菜单：把点击后的前三格写回付款 / 结果状态，重算结果，再同步全部槽位。
pub(crate) fn broadcast_merchant_state(region: &mut Region, id: PlayerId) {
    let Some(mut menu) = region.menus.remove(&id) else {
        return;
    };
    let slots = display(region, id, &menu);
    if let Some(state) = menu.merchant.as_mut() {
        state.payment = [slots[0].clone(), slots[1].clone()];
    }
    crate::merchant::slots_changed(region, id, &mut menu);
    if let Some(state) = menu.merchant.as_ref() {
        let items = display(region, id, &menu);
        let mut all = items;
        all[RESULT_SLOT_FOR_MENU] = state.result.clone();
        let state_id = menu.take_full_state(&all);
        region.links.send(
            id,
            &ContainerSetContent {
                container_id: menu.container_id,
                state_id,
                items: &all,
                carried: &menu.carried,
            },
        );
    }
    region.menus.insert(id, menu);
}

const RESULT_SLOT_FOR_MENU: usize = 2;

/// 官方 `broadcastChanges`：只发和远程槽不一致的格，光标单独发。
fn broadcast_changes(region: &mut Region, id: PlayerId, menu: &mut Menu) {
    if matches!(menu.target, Target::Virtual(_) | Target::Window(_)) {
        // The icons never mutate and window slots are sent as they change. Check only
        // real inventory slots, without cloning a full menu (including potentially large
        // lore) every tick.
        if let Some(player) = region.players.get(&id) {
            for (i, stack) in player.inventory.slots[INVENTORY_MENU_START..OFF_HAND]
                .iter()
                .enumerate()
            {
                let index = menu.container_size + i;
                if !menu.remote_slots[index].matches(stack) {
                    menu.remote_slots[index].force(stack);
                    region.links.send(
                        id,
                        &ContainerSetSlot {
                            container_id: menu.container_id,
                            state_id: menu.next_state_id(),
                            slot: index as i16,
                            stack,
                        },
                    );
                }
            }
        }
        if let Some(carried) = menu.take_carried_change() {
            region.links.send(id, &SetCursorItem { stack: &carried });
        }
        return;
    }
    let current = network_slots(region, id, menu);
    send_changes(region, id, menu, &current);
}

fn send_changes(region: &mut Region, id: PlayerId, menu: &mut Menu, current: &[ItemStack]) {
    for (state_id, index, stack) in menu.take_slot_changes(current) {
        region.links.send(
            id,
            &ContainerSetSlot {
                container_id: menu.container_id,
                state_id,
                slot: index as i16,
                stack: &stack,
            },
        );
    }
    if let Some(carried) = menu.take_carried_change() {
        region.links.send(id, &SetCursorItem { stack: &carried });
    }
}

/// 官方 `broadcastFullState`：每个槽都当成变了，打包成一个 `container_set_content`。
pub(crate) fn broadcast_full_state(region: &mut Region, id: PlayerId, menu: &mut Menu) {
    let items = network_slots(region, id, menu);
    let state_id = menu.take_full_state(&items);
    region.links.send(
        id,
        &ContainerSetContent {
            container_id: menu.container_id,
            state_id,
            items: &items,
            carried: &menu.carried,
        },
    );
}

/// 这名玩家会收到的槽位内容，组件原样写，和官方一样。
///
/// The slots this player receives. Components are written as they are, matching vanilla.
fn network_slots(region: &Region, id: PlayerId, menu: &Menu) -> Vec<ItemStack> {
    display(region, id, menu)
}

/// 菜单里的全部槽位：容器格加上玩家的 36 格。
///
/// Every menu slot: the container slots, then the player's 36 inventory slots.
fn display(region: &Region, id: PlayerId, menu: &Menu) -> Vec<ItemStack> {
    let mut slots = raw_container_slots(region, id, menu);
    let Some(player) = region.players.get(&id) else {
        slots.resize(menu.slots_len(), ItemStack::empty());
        return slots;
    };
    for index in 0..PLAYER_SLOTS {
        slots.push(player.inventory.slots[INVENTORY_MENU_START + index].clone());
    }
    slots
}

/// 容器自己的格。末影箱的内容在玩家身上。
///
/// The container's own slots. An ender chest's contents live on the player.
fn raw_container_slots(region: &Region, id: PlayerId, menu: &Menu) -> Vec<ItemStack> {
    if let Target::Virtual(chest) = &menu.target {
        return chest.icons.clone();
    }
    if let Target::Window(window) = &menu.target {
        return window.items.clone();
    }
    if let Some(state) = &menu.merchant {
        return vec![
            state.payment[0].clone(),
            state.payment[1].clone(),
            state.result.clone(),
        ];
    }
    // 运输船的 27 格在实体上，不是方块容器条目。
    if let Some(container_id) = menu.target.entity_container() {
        return region
            .entities
            .get(container_id)
            .and_then(|entity| match &entity.kind {
                mc_bamboo_blocks::entity::EntityKind::Boat(boat) => {
                    boat.chest.as_ref().map(|chest| chest.items.clone())
                }
                mc_bamboo_blocks::entity::EntityKind::Minecart(cart) if cart.is_container() => {
                    Some(cart.items.clone())
                }
                _ => None,
            })
            .unwrap_or_else(|| vec![ItemStack::empty(); menu.container_size]);
    }
    if matches!(menu.target, Target::EnderChest(_)) {
        return region.players.get(&id).map_or_else(
            || vec![ItemStack::empty(); menu.container_size],
            |player| player.ender_chest.slots.clone(),
        );
    }
    let mut slots = Vec::with_capacity(menu.container_size);
    for pos in menu.target.positions() {
        match region.containers.get(&pos) {
            Some(entry) => slots.extend(entry.slots.iter().cloned()),
            None => {
                let len = menu.kind.slots();
                slots.resize(slots.len() + len, ItemStack::empty());
            }
        }
    }
    slots
}

/// 把点击之后的容器格写回方块实体。双箱按位置分成前后两段。
///
/// 漏斗和发射器原来没有条目，这里按需新建，否则点开的菜单编辑会悄悄丢掉。
/// 内容变了的格子要 `setChanged`，比较器才会立刻重算。
fn write_back_containers(region: &mut Region, menu: &Menu, slots: &[ItemStack]) {
    // 点击后把容器格写回船实体的 `itemStacks`。
    if let Some(container_id) = menu.target.entity_container() {
        let count = menu.container_size;
        if slots.len() >= count {
            region
                .entities
                .with_mut(container_id, |entity| match &mut entity.kind {
                    mc_bamboo_blocks::entity::EntityKind::Boat(boat) => {
                        if let Some(chest) = &mut boat.chest
                            && chest.items.len() == count
                        {
                            chest.items.clone_from_slice(&slots[..count]);
                        }
                    }
                    mc_bamboo_blocks::entity::EntityKind::Minecart(cart)
                        if cart.is_container() && cart.items.len() == count =>
                    {
                        cart.items.clone_from_slice(&slots[..count]);
                    }
                    _ => {}
                });
        }
        return;
    }
    if slots.len() < 3 {
        return;
    }
    let _ = region;
    if menu.merchant.is_some() {
        return;
    }
    let mut offset = 0;
    let mut changed = Vec::new();
    for pos in menu.target.positions() {
        let len = menu.kind.slots();
        if offset + len <= slots.len() {
            let entry = container::entry_in(&mut region.containers, pos, menu.kind);
            if entry.slots.len() == len {
                if entry.slots.as_slice() != &slots[offset..offset + len] {
                    changed.push(pos);
                }
                entry.slots.clone_from_slice(&slots[offset..offset + len]);
            }
        }
        offset += len;
    }
    if changed.is_empty() {
        return;
    }
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    for pos in changed {
        set_changed(&mut world, pos);
    }
}

/// 官方 `ItemStack.isSameItemSameComponents`。空物品和空物品也算相同。
fn is_same_item_same_components(a: &ItemStack, b: &ItemStack) -> bool {
    a.is_same_item_same_components(b)
}

/// 官方 `ItemStack.matches`：同种物品、同样组件、数量也相同。
fn stack_matches(a: &ItemStack, b: &ItemStack) -> bool {
    a.matches(b)
}

/// 官方 `ItemStack.isSameItem`，只看物品。
fn is_same_item(a: &ItemStack, b: &ItemStack) -> bool {
    a.is_same_item(b)
}

/// 官方 `HashedStack.matches` / `HashedPatchMap.matches`。
///
/// 每一项增加的组件按存档 `Codec` 走 `HashOps`（CRC32C）得到 `HashCode.asInt()`，
/// 再和客户端发来的整数比较。移除项只比组件类型。解不开本地组件、或者某项没有
/// 存档 `Codec`（瞬态组件）时不算匹配，结果只是多发一次槽位同步。
///
/// `HashedStack.matches` / `HashedPatchMap.matches`.
///
/// Each added component is hashed with its persistent codec through `HashOps`
/// (CRC32C) and compared as `HashCode.asInt()`. Removals compare component types
/// only. A component that cannot be decoded, or that has no persistent codec,
/// does not match, so the slot is synchronized again.
fn hashed_matches(hash: &HashedStack, local: &ItemStack) -> bool {
    match hash {
        HashedStack::Empty => local.is_empty(),
        HashedStack::Item(hashed) => {
            if local.is_empty() || hashed.item != local.item || hashed.count != local.count {
                return false;
            }
            let Ok(patch) = mc_bamboo_protocol::components::ComponentPatch::from_opaque(local)
            else {
                return false;
            };
            mc_bamboo_protocol::components::archive::stack::matches_hashed(
                &patch,
                &hashed.added,
                &hashed.removed,
            )
        }
    }
}

/// 官方 `ItemStack.getMaxStackSize`：默认组件被补丁覆盖之后的上限。
fn item_max(stack: &ItemStack) -> i32 {
    stack.max_stack_size()
}

/// 官方 `Slot.getMaxStackSize(stack)`：容器上限和物品上限取小的。
fn stack_limit(stack: &ItemStack) -> i32 {
    CONTAINER_STACK_LIMIT.min(item_max(stack))
}

/// 官方 `ItemStack.isStackable`。
fn is_stackable(stack: &ItemStack) -> bool {
    stack.is_stackable()
}

/// 官方 `ItemStack.copyWithCount`。
fn copy_with_count(stack: &ItemStack, count: i32) -> ItemStack {
    if stack.is_empty() {
        return ItemStack::empty();
    }
    let mut copy = stack.clone();
    copy.count = count;
    copy
}

/// 官方 `ItemStack.split`：拿走 `amount` 个，剩下的留在原来的堆里。
fn split(stack: &mut ItemStack, amount: i32) -> ItemStack {
    let taken = copy_with_count(stack, amount.min(stack.count));
    stack.count -= taken.count;
    if stack.count <= 0 {
        *stack = ItemStack::empty();
    }
    taken
}

/// 物品对应的方块是不是潜影盒，`ShulkerBoxSlot.mayPlace` 要用。
pub(crate) fn is_shulker_box_item(stack: &ItemStack) -> bool {
    let Some(block) = rules::item(stack.item).and_then(|item| item.block) else {
        return false;
    };
    let Some(block) = usize::try_from(block)
        .ok()
        .and_then(|id| blocks::BLOCKS.get(id))
    else {
        return false;
    };
    BlockState(block.default_state).is_a(BlockAncestor::ShulkerBoxBlock)
}

pub mod replay;

/// 测试用：附魔台给 `stack` 在 `level` 级选出的附魔 ID（种子 `seed`），读当前线程绑定的
/// 那个世界的附魔标签。
///
/// For tests: the enchantment ids the enchanting table selects for `stack` at `level` (seed
/// `seed`), reading the enchantment tags of the world bound to the current thread.
#[cfg(test)]
pub(crate) fn enchanting_selection_for_tests(seed: i64, stack: &ItemStack, level: i32) -> Vec<i32> {
    let random = mc_bamboo_blocks::LegacyRandom::new(seed);
    enchantment::select(&random, stack, 2, level)
        .into_iter()
        .map(|picked| picked.id)
        .collect()
}

#[cfg(test)]
mod hot_loops;
#[cfg(test)]
mod tests;
