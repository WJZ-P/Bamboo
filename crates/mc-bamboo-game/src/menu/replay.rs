//! 不碰网络和世界的菜单重放，给 `mc-bamboo-vanilla menu` 和官方菜单对比用。
//!
//! 这里跑的和 [`super::on_click`] 是同一套点击逻辑，只是把发包换成了记账：
//! 每一步之后返回菜单里的全部槽位、光标和 `state_id`。
//!
//! 客户端按“从不预测”的模型模拟：每次点击都声称自己没有改过任何槽、光标是空的。
//! 官方客户端会预测，但那是另一条路径；两边用同一个模型才比得了。

use mc_bamboo_core::BlockPos;
use mc_bamboo_protocol::{
    components::{ComponentPatch, archive::stack::component_hashes},
    item::ItemStack,
    packet::play::{ContainerInput, HashedItem},
};

use super::{Ctx, HashedStack, Menu, MerchantCtx, Target};
use crate::{
    container::ContainerKind,
    inventory::{HOTBAR_START, Inventory, OFF_HAND},
};

/// 菜单对应的方块种类。箱子要带行数，双箱是 6 行。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplayShape {
    Chest(usize),
    Hopper,
    Dispenser,
    ShulkerBox,
    /// 玩家物品栏里的 2×2。
    ///
    /// The player's 2×2 crafting grid.
    Inventory,
    Crafting,
    /// 合成器：九格材料、玩家 36 格、一个只读结果格。
    ///
    /// A crafter: nine grid slots, the player's 36 slots, and a read-only result slot.
    Crafter,
    Stonecutter,
    Smithing,
    Furnace,
    BlastFurnace,
    Smoker,
    Brewing,
    Loom,
    Grindstone,
    Anvil,
    Cartography,
    Enchantment,
    /// 商人菜单：三格（付款两格 + 结果格）加玩家 36 格。
    ///
    /// The merchant menu: three container slots (two payments and a result) plus 36 player slots.
    Merchant,
    /// `NautilusInventoryMenu`，两格坐骑物品栏。
    ///
    /// `NautilusInventoryMenu`, the two-slot mount inventory.
    NautilusMount,
}

/// 重放题里假世界的固定状态：附魔种子、地图比例/锁定、书架数和换出的新种子。
#[derive(Debug, Clone, Default)]
pub struct ReplayWorld {
    pub seed: i32,
    pub fixed: bool,
    pub map_scale: i32,
    pub map_locked: bool,
    pub bookshelves: i32,
    pub next_seed: Option<i32>,
    /// 每次成功附魔依次换出的新种子（`Player.random.nextInt()` 的序列）。
    ///
    /// The successive `Player.random.nextInt()` values from each successful
    /// enchantment.
    pub next_seeds: Vec<i32>,
    /// 官方 `Player.experienceLevel`，附魔台和铁砧的等级判定。
    pub experience_level: i32,
    /// `limited_crafting` 开着时玩家学过的配方；关着是 `None`。合成格的结果从放材料那一刻
    /// 起就按它算。
    ///
    /// The recipes the player knows while `limited_crafting` is on; `None` when it is off.
    /// Crafting results follow it from the moment ingredients go in.
    pub limited_crafting: Option<Vec<String>>,
}

impl ReplayShape {
    fn kind(self) -> ContainerKind {
        match self {
            Self::Chest(_) => ContainerKind::Chest,
            Self::Hopper => ContainerKind::Hopper,
            Self::Dispenser => ContainerKind::Dispenser,
            Self::ShulkerBox => ContainerKind::ShulkerBox,
            Self::Inventory
            | Self::Crafting
            | Self::Stonecutter
            | Self::Smithing
            | Self::Furnace
            | Self::BlastFurnace
            | Self::Smoker
            | Self::Brewing
            | Self::Loom
            | Self::Grindstone
            | Self::Anvil
            | Self::Cartography
            | Self::Enchantment
            | Self::Crafter
            | Self::NautilusMount
            | Self::Merchant => ContainerKind::Chest,
        }
    }

    fn workstation(self) -> Option<super::station::WorkKind> {
        use super::station::WorkKind;
        match self {
            Self::Inventory => Some(WorkKind::Inventory),
            Self::Crafting => Some(WorkKind::Crafting),
            Self::Crafter => Some(WorkKind::Crafter),
            Self::Stonecutter => Some(WorkKind::Stonecutter),
            Self::Smithing => Some(WorkKind::Smithing),
            Self::Furnace => Some(WorkKind::Furnace),
            Self::BlastFurnace => Some(WorkKind::BlastFurnace),
            Self::Smoker => Some(WorkKind::Smoker),
            Self::Brewing => Some(WorkKind::Brewing),
            Self::Loom => Some(WorkKind::Loom),
            Self::Grindstone => Some(WorkKind::Grindstone),
            Self::Anvil => Some(WorkKind::Anvil),
            Self::Cartography => Some(WorkKind::Cartography),
            Self::Enchantment => Some(WorkKind::Enchantment),
            Self::NautilusMount => Some(WorkKind::NautilusMount),
            _ => None,
        }
    }

    /// 工作台、熔炉、酿造台这一类，格子不在单独的容器里。
    ///
    /// Crafting, furnaces, and the brewing stand keep their grid on the menu itself.
    pub fn is_workstation(self) -> bool {
        self.workstation().is_some()
    }

    /// 合成格的材料放进菜单时要往后挪一格，结果格是算出来的。
    ///
    /// Crafting ingredients land one slot later. The result slot is computed.
    fn seed_slot(self, index: usize) -> Option<usize> {
        match self {
            Self::Inventory | Self::Crafting => Some(index + 1),
            Self::Stonecutter
            | Self::Smithing
            | Self::Furnace
            | Self::BlastFurnace
            | Self::Smoker
            | Self::Brewing
            | Self::Loom
            | Self::Grindstone
            | Self::Anvil
            | Self::Cartography
            | Self::Enchantment
            | Self::Crafter
            | Self::NautilusMount => Some(index),
            _ => None,
        }
    }

    fn slots(self) -> usize {
        match self {
            Self::Chest(rows) => rows * 9,
            Self::Merchant => 3,
            _ => self.kind().slots(),
        }
    }
}

/// 一次点击之后菜单的样子。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    /// 菜单里的全部槽位，前几格是容器的，后面是玩家的 36 格。
    pub slots: Vec<ItemStack>,
    pub carried: ItemStack,
    pub state_id: i32,
    /// 进度条和切石机选中项。箱子没有。
    ///
    /// Progress bars and the stonecutter selection. Chests have none.
    pub data: Vec<i32>,
}

/// 一个打开着的菜单，只有点击逻辑，没有世界。
pub struct Replay {
    menu: Menu,
    container: Vec<ItemStack>,
    inventory: Inventory,
    creative: bool,
    station: Option<super::station::Station>,
    merchant: Option<MerchantReplay>,
    /// 最近一次点击补发的槽位和光标，菜单对拍用它检查收纳袋选中格。
    last_resend: (Vec<i16>, bool),
}

/// 商人菜单的重放状态：交易表和选中提示。付款格和结果格在 `container[0..3]` 里。
pub struct MerchantReplay {
    pub offers: Vec<mc_bamboo_protocol::merchant::MerchantOffer>,
    pub selection_hint: i32,
}

impl Replay {
    /// `container` 和 `inventory` 都是 `(物品 ID, 数量)`，空位用 `(0, 0)`。
    /// 物品栏按官方 `Inventory` 的下标给，0 到 8 是快捷栏，9 到 35 是背包，40 是副手。
    pub fn new(shape: ReplayShape, container: &[(i32, i32)], inventory: &[(i32, i32)]) -> Self {
        let size = shape.slots();
        let mut slots = vec![ItemStack::empty(); size];
        for (index, &(item, count)) in container.iter().enumerate().take(size) {
            slots[index] = stack(item, count);
        }
        let mut player = Inventory::default();
        for (index, &(item, count)) in inventory.iter().enumerate() {
            if let Some(slot) = official_slot(index) {
                player.slots[slot] = stack(item, count);
            }
        }
        Self {
            menu: Menu::new(
                1,
                shape.kind(),
                Target::Single(BlockPos::new(0, 0, 0)),
                size,
            ),
            container: slots,
            inventory: player,
            creative: true,
            station: None,
            merchant: None,
            last_resend: (Vec::new(), false),
        }
    }

    /// 商人菜单：`offers` 是固定交易表，付款两格和结果格是 `container` 的前三格。
    ///
    /// A merchant menu: `offers` is the fixed trade list; the two payment slots and
    /// the result slot are the first three container slots.
    pub fn merchant(
        offers: Vec<mc_bamboo_protocol::merchant::MerchantOffer>,
        container: &[(i32, i32)],
        inventory: &[(i32, i32)],
    ) -> Self {
        let mut replay = Self::new(ReplayShape::Merchant, container, inventory);
        replay.merchant = Some(MerchantReplay {
            offers,
            selection_hint: 0,
        });
        // 打开时先按付款重算一次结果格。
        replay.settle();
        replay
    }

    /// 按当前付款和选中提示重算结果格。
    fn settle(&mut self) {
        let Some(merchant) = &self.merchant else {
            return;
        };
        let a = self.container[0].clone();
        let b = self.container[1].clone();
        self.container[2] =
            crate::merchant::active_offer_index(&merchant.offers, &a, &b, merchant.selection_hint)
                .map(|index| merchant.offers[index].result.clone())
                .unwrap_or_else(ItemStack::empty);
    }

    /// 选中的交易（`ServerboundSelectTradePacket`），自动填付款格。
    pub fn select_trade(&mut self, slot: i32) {
        let Some(merchant) = &mut self.merchant else {
            return;
        };
        merchant.selection_hint = slot.max(0);
        if slot < 0 || slot as usize >= merchant.offers.len() {
            return;
        }
        // 旧付款搬回背包，两格都空时按选中交易自动填。
        for payment in [0, 1] {
            if self.container[payment].is_empty() {
                continue;
            }
            let mut stack = std::mem::take(&mut self.container[payment]);
            if !crate::merchant::move_payment_to_inventory(&mut self.inventory, &mut stack) {
                self.container[payment] = stack;
                return;
            }
        }
        if self.container[0].is_empty() && self.container[1].is_empty() {
            let offer = &merchant.offers[slot as usize];
            crate::merchant::move_from_inventory_to_payment(
                &mut self.inventory,
                &mut self.container[0],
                &offer.base_cost_a,
                |_| {},
            );
            if let Some(cost) = &offer.cost_b {
                crate::merchant::move_from_inventory_to_payment(
                    &mut self.inventory,
                    &mut self.container[1],
                    cost,
                    |_| {},
                );
            }
        }
        self.settle();
        // `broadcastChanges`：为每个变过的槽加 state_id，和点击一样。
        let slots = self.menu_slots();
        self.menu.take_slot_changes(&slots);
        self.menu.take_carried_change();
    }

    /// 工作台菜单。`grid` 是菜单自己的材料格，空位用 `(0, 0)`，按顺序放进去。
    ///
    /// A workstation menu. `grid` is the menu's own ingredient slots, with `(0, 0)` for empty ones,
    /// applied in order.
    pub fn workstation(
        shape: ReplayShape,
        grid: &[(i32, i32)],
        inventory: &[(i32, i32)],
        data: &[i32],
        creative: bool,
        world: ReplayWorld,
    ) -> Self {
        let kind = shape.workstation().expect("workstation shape");
        let mut seeds = Vec::new();
        for (index, &(item, count)) in grid.iter().enumerate() {
            if item == 0 || count <= 0 {
                continue;
            }
            if let Some(slot) = shape.seed_slot(index) {
                seeds.push((slot, stack(item, count)));
            }
        }
        let mut replay = Self::new(ReplayShape::Chest(1), &[], &[]);
        replay.creative = creative;
        let station = super::station::prepare_replay(
            kind,
            &bamboo_inventory(inventory),
            &seeds,
            data,
            creative,
            world,
        );
        replay.station = Some(station);
        replay
    }

    /// `NautilusInventoryMenu` 的重放：两格（鞍、身体）加玩家 36 格。
    ///
    /// Replay of `NautilusInventoryMenu`: saddle, body and the player's 36 slots.
    pub fn nautilus_mount(
        container: &[(i32, i32)],
        inventory: &[(i32, i32)],
        creative: bool,
    ) -> Self {
        let mut nautilus = mc_bamboo_blocks::entity::mob::Mob::new(
            mc_bamboo_blocks::entity::mob::MobType::Nautilus,
        );
        mc_bamboo_blocks::entity::mob::tame::set_tame(&mut nautilus, true, false);
        Self::mount(&nautilus, 0, container, inventory, creative)
    }

    /// `HorseInventoryMenu` / `NautilusInventoryMenu` 的重放：鞍、身体、`columns` 列箱子格加玩家
    /// 36 格。`mount` 给出鞍位能不能用（`canUseSlot`）和实体类型（`isEquippableInSlot`）。
    ///
    /// Replay of `HorseInventoryMenu` / `NautilusInventoryMenu`: saddle, body, `columns`
    /// chest columns and the player's 36 slots. `mount` decides whether the saddle slot is
    /// usable (`canUseSlot`) and the entity type (`isEquippableInSlot`).
    pub fn mount(
        mount: &mc_bamboo_blocks::entity::mob::Mob,
        columns: u8,
        container: &[(i32, i32)],
        inventory: &[(i32, i32)],
        creative: bool,
    ) -> Self {
        let seeds: Vec<(usize, ItemStack)> = container
            .iter()
            .take(2 + 3 * usize::from(columns))
            .enumerate()
            .filter(|(_, entry)| entry.0 != 0 && entry.1 > 0)
            .map(|(index, &(item, count))| (index, stack(item, count)))
            .collect();
        let station = super::station::prepare_mount_replay(
            &bamboo_inventory(inventory),
            &seeds,
            creative,
            mount,
            columns,
        );
        let mut replay = Self::new(ReplayShape::Chest(1), &[], &[]);
        replay.creative = creative;
        replay.station = Some(station);
        replay
    }

    /// `ServerboundRenameItemPacket`。官方只认铁砧菜单。
    pub fn rename(&mut self, name: &str) -> Snapshot {
        if let Some(station) = self.station.as_mut() {
            let view = station.replay_rename(name);
            return Self::from_station(view);
        }
        self.snapshot()
    }

    /// 非创造模式时中键克隆什么也不做。
    pub fn set_creative(&mut self, creative: bool) {
        self.creative = creative;
        if let Some(station) = self.station.as_mut() {
            station.set_replay_creative(creative);
        }
    }

    /// 打开之前换掉工作台自己的一格。织布机和砂轮的材料补丁走这里。
    ///
    /// Replace one of the workstation's own slots before the menu opens. Loom and grindstone
    /// ingredient patches use this.
    pub fn reseed(&mut self, index: usize, stack: ItemStack) {
        if let Some(station) = self.station.as_mut() {
            station.replay_replace(index, stack);
        }
    }

    /// 打开之前换掉容器里的一格。组件点击题用它放上带补丁的物品。
    ///
    /// Replace one container slot before the menu opens.
    pub fn set_container(&mut self, index: usize, stack: ItemStack) {
        if index < self.container.len() {
            self.container[index] = stack;
        }
    }

    /// 模拟 `sendAllDataToRemote`，打开菜单后的第一个 state_id 是 1。
    /// 工作台如果事先放了合成材料，每次重算结果还会再加一次。
    ///
    /// Simulates `sendAllDataToRemote`. The first state id is 1.
    /// A workstation that was seeded with crafting ingredients increments once more per recompute.
    pub fn open(&mut self) -> Snapshot {
        if let Some(station) = self.station.as_mut() {
            let view = station.replay_open();
            return Self::from_station(view);
        }
        let slots = self.menu_slots();
        self.menu.take_full_state(&slots);
        self.snapshot()
    }

    /// 点一下。槽位不合法时和官方一样什么也不做。
    pub fn click(&mut self, slot: i16, button: i8, input: ContainerInput) -> Snapshot {
        if let Some(station) = self.station.as_mut() {
            let view = station.replay_click(i32::from(slot), i32::from(button), input);
            return Self::from_station(view);
        }
        if !self.menu.valid_slot_index(slot) {
            return self.snapshot();
        }
        let mut thrown = Vec::new();
        let mut sounds = Vec::new();
        let mut answer = Default::default();
        let mut ctx = Ctx {
            kind: self.menu.kind,
            container_size: self.menu.container_size,
            container: &mut self.container,
            inventory: &mut self.inventory,
            carried: &mut self.menu.carried,
            quickcraft_status: &mut self.menu.quickcraft_status,
            quickcraft_type: &mut self.menu.quickcraft_type,
            quickcraft_slots: &mut self.menu.quickcraft_slots,
            creative: self.creative,
            thrown: &mut thrown,
            rules: None,
            merchant: self.merchant.as_mut().map(|m| MerchantCtx {
                offers: &mut m.offers,
                selection_hint: &mut m.selection_hint,
                answer: &mut answer,
            }),
            sounds: &mut sounds,
        };
        super::do_click(&mut ctx, i32::from(slot), i32::from(button), input);
        // 客户端从不预测，回传的总是空光标。
        self.menu.remote_carried.receive(HashedStack::Empty);
        let slots = self.menu_slots();
        let resent = self
            .menu
            .take_slot_changes(&slots)
            .iter()
            .map(|(_, index, _)| *index as i16)
            .collect();
        // 菜单 oracle 的客户端从不预测，每次点击都把光标回传成空物品；
        // 服务端看到的光标因此总是会被补发一次。`Sync` 的 sendCarriedChange
        // 不推进 stateId，也不算槽位补发，这里同样不把它记进 resent。
        let _ = self.menu.take_carried_change();
        self.last_resend = (resent, false);
        self.snapshot()
    }

    /// 最近一次点击补发了哪些槽位，光标有没有补发。
    pub fn take_last_resend(&self) -> (Vec<i16>, bool) {
        self.last_resend.clone()
    }

    /// `ServerboundSelectBundleItemPacket`：`AbstractContainerMenu.setSelectedBundleItemIndex`。
    pub fn select_bundle(&mut self, slot: i16, selected: i32) {
        if self.station.is_some() {
            return;
        }
        let Ok(slot) = usize::try_from(slot) else {
            return;
        };
        let stack = if slot < self.container.len() {
            self.container.get_mut(slot)
        } else {
            let inventory_slot = slot - self.container.len() + super::INVENTORY_MENU_START;
            self.inventory.slots.get_mut(inventory_slot)
        };
        if let Some(stack) = stack {
            mc_bamboo_protocol::components::bundle::toggle_selected(stack, selected);
        }
    }

    /// 切石机的 `container_button_click`。别的菜单点了等于没点。
    ///
    /// The stonecutter's `container_button_click`. Other menus ignore it.
    pub fn button(&mut self, button: i8) -> Snapshot {
        if let Some(station) = self.station.as_mut() {
            let view = station.replay_button(i32::from(button));
            return Self::from_station(view);
        }
        self.snapshot()
    }

    /// 官方 `MultiPlayerGameMode.handleContainerInput` 的预测：变过的槽和光标都回传
    /// `HashedStack.create`。返回这次服务端补发的槽位，以及光标有没有被补发。
    ///
    /// The predicting client from `MultiPlayerGameMode.handleContainerInput`.
    /// Returns the slots the server resent, and whether the carried item was resent.
    pub fn click_predicting(
        &mut self,
        slot: i16,
        button: i8,
        input: ContainerInput,
    ) -> (Snapshot, Vec<i16>, bool) {
        if !self.menu.valid_slot_index(slot) {
            return (self.snapshot(), Vec::new(), false);
        }
        let before = self.menu_slots();
        let mut thrown = Vec::new();
        let mut sounds = Vec::new();
        let mut answer = Default::default();
        let mut ctx = Ctx {
            kind: self.menu.kind,
            container_size: self.menu.container_size,
            container: &mut self.container,
            inventory: &mut self.inventory,
            carried: &mut self.menu.carried,
            quickcraft_status: &mut self.menu.quickcraft_status,
            quickcraft_type: &mut self.menu.quickcraft_type,
            quickcraft_slots: &mut self.menu.quickcraft_slots,
            creative: self.creative,
            thrown: &mut thrown,
            rules: None,
            merchant: self.merchant.as_mut().map(|m| MerchantCtx {
                offers: &mut m.offers,
                selection_hint: &mut m.selection_hint,
                answer: &mut answer,
            }),
            sounds: &mut sounds,
        };
        super::do_click(&mut ctx, i32::from(slot), i32::from(button), input);
        let after = self.menu_slots();
        for (index, (previous, current)) in before.iter().zip(&after).enumerate() {
            if !previous.matches(current) {
                self.menu.remote_slots[index].receive(hashed_stack(current));
            }
        }
        self.menu
            .remote_carried
            .receive(hashed_stack(&self.menu.carried));
        let resent = self
            .menu
            .take_slot_changes(&after)
            .iter()
            .map(|(_, index, _)| *index as i16)
            .collect();
        let carried_resent = self.menu.take_carried_change().is_some();
        (self.snapshot(), resent, carried_resent)
    }

    /// 配方书里点了一个配方（`place_recipe`）：`display` 是显示 ID；`limited_crafting` 跟着
    /// [`ReplayWorld::limited_crafting`]。官方 `handlePlaceRecipe` 的检查（学没学过、放不放
    /// 得下）由调用方做。返回之后的菜单、发出的包和丢在地上的物品堆；不是工作台菜单或者显示 ID
    /// 不存在时什么也不做。
    ///
    /// A recipe clicked in the recipe book (`place_recipe`): `display` is the display id;
    /// `limited_crafting` follows [`ReplayWorld::limited_crafting`]. The checks of official
    /// `handlePlaceRecipe` (known, placeable) are the caller's. Returns the menu afterwards,
    /// the packets sent and the stacks dropped; nothing happens without a workstation menu or
    /// for an unknown display id.
    pub fn place_recipe(
        &mut self,
        display: i32,
        use_max_items: bool,
    ) -> (Snapshot, Vec<super::station::PlacePacket>, Vec<ItemStack>) {
        let entry = mc_bamboo_recipes::RecipeDisplays::global().entry(display);
        let (packets, thrown) = match (self.station.as_mut(), entry) {
            (Some(station), Some(entry)) => station.replay_place(entry, use_max_items),
            _ => (Vec::new(), Vec::new()),
        };
        (self.snapshot(), packets, thrown)
    }

    pub fn snapshot(&self) -> Snapshot {
        if let Some(station) = &self.station {
            return Self::from_station(station.replay_view());
        }
        Snapshot {
            slots: self.menu_slots(),
            carried: self.menu.carried.clone(),
            state_id: self.menu.state_id,
            data: Vec::new(),
        }
    }

    fn from_station(view: super::station::StationSnapshot) -> Snapshot {
        Snapshot {
            slots: view.slots,
            carried: view.carried,
            state_id: view.state_id,
            data: view.data,
        }
    }

    /// 菜单看到的槽位：容器的格加上玩家物品栏的 36 格，顺序和官方一样。
    fn menu_slots(&self) -> Vec<ItemStack> {
        let mut slots = self.container.clone();
        slots.extend_from_slice(&self.inventory.slots[super::INVENTORY_MENU_START..OFF_HAND]);
        slots
    }
}

/// 官方 `Inventory` 的下标换算成菜单槽位。盔甲的 36 到 39 不在菜单里，但重放时也放上，
/// 免得以后有人从这里取。
fn official_slot(index: usize) -> Option<usize> {
    match index {
        0..=8 => Some(HOTBAR_START + index),
        9..=35 => Some(index),
        36..=39 => Some(OFF_HAND - 1 - index),
        40 => Some(OFF_HAND),
        _ => None,
    }
}

fn bamboo_inventory(official: &[(i32, i32)]) -> Vec<ItemStack> {
    let mut slots = vec![ItemStack::empty(); 46];
    for (index, &(item, count)) in official.iter().enumerate() {
        if let Some(slot) = official_slot(index) {
            slots[slot] = stack(item, count);
        }
    }
    slots
}

/// 官方 `HashedStack.create`。算不出哈希时放一个对不上的值，服务端会把这格再发一次。
///
/// `HashedStack.create`. A value that cannot be hashed does not match, so the
/// server sends the slot again.
fn hashed_stack(stack: &ItemStack) -> HashedStack {
    if stack.is_empty() {
        return HashedStack::Empty;
    }
    let Ok(patch) = ComponentPatch::from_opaque(stack) else {
        return hashed_mismatch(stack);
    };
    match component_hashes(&patch) {
        Some(hashed) => HashedStack::Item(HashedItem {
            item: stack.item,
            count: stack.count,
            added: hashed.added,
            removed: hashed.removed,
        }),
        None => hashed_mismatch(stack),
    }
}

fn hashed_mismatch(stack: &ItemStack) -> HashedStack {
    HashedStack::Item(HashedItem {
        item: stack.item,
        count: stack.count,
        added: vec![(i32::MIN, 0)],
        removed: Vec::new(),
    })
}

fn stack(item: i32, count: i32) -> ItemStack {
    if item == 0 || count <= 0 {
        ItemStack::empty()
    } else {
        ItemStack::new(item, count)
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::merchant::{ItemCost, MerchantOffer};

    use super::*;

    fn emerald_for_apple() -> MerchantOffer {
        MerchantOffer {
            base_cost_a: ItemCost::new(items::EMERALD, 1),
            cost_b: None,
            result: ItemStack::new(items::APPLE, 1),
            uses: 0,
            max_uses: 12,
            reward_exp: true,
            special_price_diff: 0,
            demand: 0,
            price_multiplier: 0.0,
            xp: 1,
        }
    }

    /// 商人菜单：付款放进结果格，取出即完成交易。
    #[test]
    fn merchant_take_completes_the_trade() {
        let mut replay = Replay::merchant(vec![emerald_for_apple()], &[(items::EMERALD, 1)], &[]);
        let snapshot = replay.open();
        assert_eq!(snapshot.slots[2], ItemStack::new(items::APPLE, 1));
        let after = replay.click(2, 0, ContainerInput::Pickup);
        assert_eq!(after.carried, ItemStack::new(items::APPLE, 1));
        assert!(after.slots[0].is_empty(), "付款应该被扣掉");
        assert!(after.slots[2].is_empty(), "结果格应该清空");
    }

    /// 结果格 Shift 点击会连续交易，直到付款不够：2 个绿宝石换 2 个苹果。
    #[test]
    fn merchant_shift_click_trades_repeatedly() {
        let mut replay = Replay::merchant(vec![emerald_for_apple()], &[(items::EMERALD, 2)], &[]);
        replay.open();
        let after = replay.click(2, 0, ContainerInput::QuickMove);
        // 两次交易：付款扣光，两个苹果搬进背包（结果格清空）。
        assert!(after.slots[0].is_empty(), "付款应该被扣光");
        assert!(after.slots[2].is_empty(), "结果格应该清空");
        let apples = after
            .slots
            .iter()
            .filter(|stack| stack.item == items::APPLE)
            .map(|stack| stack.count)
            .sum::<i32>();
        assert_eq!(apples, 2, "Shift 点击应该连续换到两个苹果");
    }

    /// 打开后是全空的菜单，state_id 从 1 开始。
    #[test]
    fn opening_a_chest_starts_with_state_one() {
        let mut replay = Replay::new(ReplayShape::Chest(3), &[], &[]);
        let snapshot = replay.open();
        assert_eq!(snapshot.state_id, 1);
        assert_eq!(snapshot.slots.len(), 63);
        assert!(snapshot.slots.iter().all(ItemStack::is_empty));
    }

    /// 从物品栏拿起一格放进箱子，槽位和光标都对。
    #[test]
    fn a_pickup_moves_a_stack_into_the_container() {
        let mut inventory = vec![(0, 0); 41];
        inventory[0] = (items::STONE, 10);
        let mut replay = Replay::new(ReplayShape::Chest(3), &[], &inventory);
        replay.open();

        // 27 格容器之后是 27 格背包，再往后才是快捷栏，所以快捷栏第一格是 54。
        let empty = replay.click(54, 0, ContainerInput::Pickup);
        assert_eq!(empty.carried, ItemStack::new(items::STONE, 10));

        let placed = replay.click(0, 0, ContainerInput::Pickup);
        assert_eq!(placed.slots[0], ItemStack::new(items::STONE, 10));
        assert!(placed.carried.is_empty());
    }

    /// 拖动时同一个槽位经过两次只算一次，和官方的 Set<Slot> 一样。
    #[test]
    fn dragging_over_one_slot_twice_places_one_item() {
        let mut inventory = vec![(0, 0); 41];
        inventory[0] = (items::STONE, 10);
        let mut replay = Replay::new(ReplayShape::Chest(3), &[], &inventory);
        replay.open();

        replay.click(54, 0, ContainerInput::Pickup);
        replay.click(54, 4, ContainerInput::QuickCraft);
        replay.click(54, 5, ContainerInput::QuickCraft);
        replay.click(54, 5, ContainerInput::QuickCraft);
        let snapshot = replay.click(54, 6, ContainerInput::QuickCraft);

        assert_eq!(snapshot.slots[54], ItemStack::new(items::STONE, 1));
        assert_eq!(snapshot.carried, ItemStack::new(items::STONE, 9));
    }

    /// 官方物品栏下标和菜单槽位的换算。
    #[test]
    fn official_slots_map_to_the_menu_order() {
        assert_eq!(official_slot(0), Some(36));
        assert_eq!(official_slot(8), Some(44));
        assert_eq!(official_slot(9), Some(9));
        assert_eq!(official_slot(35), Some(35));
        assert_eq!(official_slot(36), Some(8));
        assert_eq!(official_slot(39), Some(5));
        assert_eq!(official_slot(40), Some(45));
        assert_eq!(official_slot(41), None);
    }

    /// 一格橡木原木放进工作台，打开之后结果是四块木板，state id 被重算和整包各推进一次。
    #[test]
    fn a_crafting_table_opens_with_planks() {
        let grid = [(items::OAK_LOG, 1)];
        let mut replay = Replay::workstation(
            ReplayShape::Crafting,
            &grid,
            &[],
            &[],
            false,
            ReplayWorld::default(),
        );
        let snapshot = replay.open();
        assert_eq!(snapshot.slots[0], ItemStack::new(items::OAK_PLANKS, 4));
        assert_eq!(snapshot.slots[1], ItemStack::new(items::OAK_LOG, 1));
        assert_eq!(snapshot.state_id, 2);
    }
}
