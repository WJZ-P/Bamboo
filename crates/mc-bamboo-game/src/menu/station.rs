//! 工作台菜单：玩家 2×2、工作台、合成器、切石机、锻造台、熔炉系列、酿造台、织布机、砂轮。
//!
//! 点击顺序照官方 `AbstractContainerMenu.doClick`。每种菜单的 `quickMoveStack`
//! 各自翻译，不共用。`slotsChanged` 查配方时不带提示：官方 `CraftingMenu.slotsChanged`
//! 传的就是 `null`，提示只给 `place_recipe` 摆完之后那一次用（见 `place` 子模块）。
//!
//! Workstation menus: the player 2×2, crafting table, crafter, stonecutter, smithing table,
//! furnaces, brewing stand, loom, and grindstone.
//!
//! Clicks follow `AbstractContainerMenu.doClick`. Each menu has its own `quickMoveStack`.
//! Recipe lookup from `slotsChanged` passes no hint: vanilla `CraftingMenu.slotsChanged`
//! passes `null`. The hint is only for the one lookup after `place_recipe` (see `place`).

use mc_bamboo_blocks::{
    BlockState, LegacyRandom, World,
    behaviour::{
        machines::{BrewingStandEntity, FurnaceEntity},
        misc::beacon::{
            BeaconBlockEntity, DATA_PRIMARY, DATA_SECONDARY, NUM_DATA_VALUES as BEACON_DATA_LEN,
            encode_effect, validate_effects,
        },
    },
    hopper::set_changed,
    state::TRIGGERED,
};
use mc_bamboo_core::{Aabb, BlockPos, Vec3};
use mc_bamboo_data::{
    CookingKind, Recipe, RecipeType, blocks, items, registries::menu, sounds, tags::item_tags,
};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{
        ContainerInput, ContainerSetContent, ContainerSetData, ContainerSetSlot, GameMode,
        HashedStack, OpenScreen, SetCursorItem,
    },
    text::Component,
};
use mc_bamboo_recipes::{
    CraftingContext, CraftingInput, RecipeHandle, RecipeProperty, RecipeSource, SmithingInput,
    assemble, equipment_slot_for_item, is_brewing_fuel, is_cooking_fuel, is_equippable_in_slot,
    remaining_items,
};
use mc_bamboo_world::store::ChunkStore;
use tracing::{debug, warn};

use super::{
    ClickPacket, ContainerKind, Menu, RemoteSlot, Target, anvil, cartography, enchantment,
    grindstone, loom,
};
use crate::{
    container::{self, CONTAINER_BUFFER},
    inbound::PlayerId,
    inventory::Inventory,
    player::Player,
    region::Region,
};

mod crafted;
mod pack_replay;
pub use pack_replay::replay_pack_menu;
mod mount;
mod place;

pub(crate) use mount::open as open_mount;
pub use place::PlacePacket;
use place::limited_for;
pub(crate) use place::{place_in_inventory, place_in_menu};

const STATE_ID_MASK: i32 = 32767;
const CONTAINER_STACK_LIMIT: i32 = 99;
/// 玩家物品栏菜单的槽位数，和 `Inventory.slots` 一样长。
const INVENTORY_SLOTS: usize = 46;
/// 装备槽的网络 ID。脚、腿、胸、头、副手。
const SLOT_FEET: i32 = 1;
const SLOT_OFFHAND: i32 = 5;

/// 没有方块菜单时，2×2 合成的光标和远程槽。
///
/// Cursor and remote slots for the 2×2 grid while no block menu is open.
pub(crate) struct InventoryCursor {
    recipe_used: Option<RecipeHandle>,
    answer: Option<Box<Answer>>,
    carried: ItemStack,
    remote_slots: Vec<RemoteSlot>,
    remote_carried: RemoteSlot,
    quickcraft_status: i32,
    quickcraft_type: i32,
    quickcraft_slots: Vec<usize>,
    /// 服务端改了、还没发给客户端的物品栏槽位，按槽号记位。盔甲受击扣耐久时标记，
    /// 玩家 tick 里没开别的菜单时统一发出去（官方 `inventoryMenu.broadcastChanges`）。
    ///
    /// Inventory slots the server changed but has not sent yet, one bit per slot. Armour
    /// durability marks them on hurt; the player tick sends them while no other menu is
    /// open (vanilla `inventoryMenu.broadcastChanges`).
    pending_sync: u64,
}

impl InventoryCursor {
    pub(crate) fn carried(&self) -> &ItemStack {
        &self.carried
    }

    #[cfg(test)]
    pub(crate) fn hold(&mut self, stack: ItemStack) {
        self.carried = stack;
    }

    pub(crate) fn new() -> Self {
        Self {
            answer: None,
            carried: ItemStack::empty(),
            remote_slots: vec![RemoteSlot::synchronized(); INVENTORY_SLOTS],
            remote_carried: RemoteSlot::synchronized(),
            quickcraft_status: 0,
            quickcraft_type: 0,
            quickcraft_slots: Vec::new(),
            pending_sync: 0,
            recipe_used: None,
        }
    }

    fn force_slot(&mut self, slot: usize, stack: &ItemStack) {
        if let Some(remote) = self.remote_slots.get_mut(slot) {
            remote.force(stack);
        }
        if slot < INVENTORY_SLOTS {
            self.pending_sync &= !(1_u64 << slot);
        }
    }
}

/// 没开别的菜单时改玩家物品栏菜单的光标（`/item` 的 `player.cursor`），随即像官方
/// `inventoryMenu.broadcastChanges` 那样发 `set_cursor_item`。
///
/// Set the inventory menu's cursor while no other menu is open (`/item`'s
/// `player.cursor`), then send `set_cursor_item` like vanilla
/// `inventoryMenu.broadcastChanges`.
pub(crate) fn set_inventory_carried(
    player: &mut Player,
    links: &mut crate::links::Links,
    stack: ItemStack,
) {
    player.inventory_cursor.remote_carried.force(&stack);
    links.send(
        player.id,
        &mc_bamboo_protocol::packet::play::SetCursorItem { stack: &stack },
    );
    player.inventory_cursor.carried = stack;
}

/// 记下这一格改了、等玩家 tick 再发。
///
/// Note that this slot changed; the player tick sends it.
pub(crate) fn mark_inventory_slot(player: &mut Player, slot: usize) {
    if slot < INVENTORY_SLOTS {
        player.inventory_cursor.pending_sync |= 1_u64 << slot;
    }
}

/// 官方 `ServerPlayer.tick` 的 `containerMenu.broadcastChanges()` 落在物品栏菜单上的那一半：
/// 没开别的菜单的玩家，把标记过的槽一格一格发出去。开着别的菜单时留着，等关了菜单、
/// 物品栏菜单重新当家时再发。
///
/// The inventory-menu half of `containerMenu.broadcastChanges()` in vanilla
/// `ServerPlayer.tick`: for a player with no other menu open, send each marked slot. With
/// another menu open they wait until it closes and the inventory menu is current again.
pub(crate) fn broadcast_pending_inventory_slots(region: &mut Region) {
    let Region {
        players,
        menus,
        links,
        ..
    } = region;
    for (id, player) in players.iter_mut() {
        let pending = player.inventory_cursor.pending_sync;
        if pending == 0 || menus.contains_key(id) {
            continue;
        }
        for slot in 0..INVENTORY_SLOTS {
            if pending & (1_u64 << slot) != 0 {
                crate::inventory::send_slot(player, links, slot);
            }
        }
    }
}

/// `send_slot` 已经把这一格发给客户端了，远程槽记成一致。
///
/// `send_slot` already told the client. Mark the remote slot as matching.
pub(crate) fn note_inventory_slot(player: &mut Player, slot: usize) {
    if let Some(stack) = player.inventory.slots.get(slot) {
        let stack = stack.clone();
        player.inventory_cursor.force_slot(slot, &stack);
    }
}

/// 整套物品栏和光标刚发给客户端：远程槽全部记成一致，待发的标记清掉（官方
/// `sendAllDataToRemote` 里更新 `remoteSlots` / `remoteCarried` 的部分）。
///
/// The whole inventory and the cursor were just sent: every remote slot now matches and no
/// slot is pending (the `remoteSlots` / `remoteCarried` part of vanilla
/// `sendAllDataToRemote`).
pub(crate) fn note_inventory_sent(player: &mut Player) {
    for slot in 0..INVENTORY_SLOTS {
        note_inventory_slot(player, slot);
    }
    let cursor = &mut player.inventory_cursor;
    cursor.remote_carried.force(&cursor.carried);
}

/// 打开的是哪一种菜单。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Inventory,
    Crafting,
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
    Beacon,
    /// 坐骑物品栏，`HorseInventoryMenu`；带箱子的列数。
    ///
    /// A mount inventory, `HorseInventoryMenu`, carrying its chest columns.
    Mount(u8),
}

impl Kind {
    fn from_block(state: u32) -> Option<Self> {
        let id = BlockState(state).block_id();
        let is = |block: u32| BlockState(block).block_id() == id;
        if is(blocks::CRAFTING_TABLE) {
            Some(Self::Crafting)
        } else if is(blocks::CRAFTER) {
            Some(Self::Crafter)
        } else if is(blocks::STONECUTTER) {
            Some(Self::Stonecutter)
        } else if is(blocks::SMITHING_TABLE) {
            Some(Self::Smithing)
        } else if is(blocks::FURNACE) {
            Some(Self::Furnace)
        } else if is(blocks::BLAST_FURNACE) {
            Some(Self::BlastFurnace)
        } else if is(blocks::SMOKER) {
            Some(Self::Smoker)
        } else if is(blocks::BREWING_STAND) {
            Some(Self::Brewing)
        } else if is(blocks::LOOM) {
            Some(Self::Loom)
        } else if is(blocks::GRINDSTONE) {
            Some(Self::Grindstone)
        } else if is(blocks::ANVIL) || is(blocks::CHIPPED_ANVIL) || is(blocks::DAMAGED_ANVIL) {
            Some(Self::Anvil)
        } else if is(blocks::CARTOGRAPHY_TABLE) {
            Some(Self::Cartography)
        } else if is(blocks::ENCHANTING_TABLE) {
            Some(Self::Enchantment)
        } else if is(blocks::BEACON) {
            Some(Self::Beacon)
        } else {
            None
        }
    }

    fn slot_count(self) -> usize {
        match self {
            Self::Inventory | Self::Crafting | Self::Crafter => 46,
            Self::Stonecutter => 38,
            Self::Smithing => 40,
            Self::Furnace | Self::BlastFurnace | Self::Smoker => 39,
            Self::Brewing => 41,
            Self::Loom => 40,
            Self::Grindstone => 39,
            Self::Anvil | Self::Cartography => 39,
            Self::Enchantment => 38,
            Self::Beacon => 37,
            Self::Mount(_) => self.player_start() + 36,
        }
    }

    fn data_len(self) -> usize {
        match self {
            Self::Stonecutter | Self::Smithing | Self::Loom | Self::Anvil => 1,
            Self::Furnace | Self::BlastFurnace | Self::Smoker | Self::Brewing => 4,
            Self::Enchantment => enchantment::DATA_LEN,
            Self::Beacon => BEACON_DATA_LEN,
            // 九个禁用位加一个 `triggered`，官方 `CrafterBlockEntity.NUM_DATA`。
            Self::Crafter => 10,
            _ => 0,
        }
    }

    /// 玩家背包第一格在菜单里的下标。
    fn player_start(self) -> usize {
        match self {
            Self::Inventory => 9,
            Self::Crafting => 10,
            Self::Crafter => 9,
            Self::Stonecutter => 2,
            Self::Smithing => 4,
            Self::Furnace | Self::BlastFurnace | Self::Smoker => 3,
            Self::Brewing => 5,
            Self::Loom => 4,
            Self::Grindstone => 3,
            Self::Anvil | Self::Cartography => 3,
            Self::Enchantment => 2,
            Self::Beacon => 1,
            // 鞍、身体，再加三行箱子。
            // Saddle, body, then three rows of chest.
            Self::Mount(columns) => 2 + 3 * usize::from(columns),
        }
    }

    fn machine_len(self) -> usize {
        match self {
            Self::Furnace | Self::BlastFurnace | Self::Smoker => 3,
            Self::Brewing => 5,
            _ => 0,
        }
    }

    fn cooking(self) -> Option<CookingKind> {
        match self {
            Self::Furnace => Some(CookingKind::Smelting),
            Self::BlastFurnace => Some(CookingKind::Blasting),
            Self::Smoker => Some(CookingKind::Smoking),
            _ => None,
        }
    }

    fn is_furnace(self) -> bool {
        self.cooking().is_some()
    }

    fn menu_type(self) -> i32 {
        match self {
            Self::Crafting | Self::Inventory => menu::CRAFTING,
            Self::Crafter => menu::CRAFTER_3X3,
            Self::Furnace => menu::FURNACE,
            Self::BlastFurnace => menu::BLAST_FURNACE,
            Self::Smoker => menu::SMOKER,
            Self::Stonecutter => menu::STONECUTTER,
            Self::Smithing => menu::SMITHING,
            Self::Brewing => menu::BREWING_STAND,
            Self::Loom => menu::LOOM,
            Self::Grindstone => menu::GRINDSTONE,
            Self::Anvil => menu::ANVIL,
            Self::Cartography => menu::CARTOGRAPHY_TABLE,
            Self::Enchantment => menu::ENCHANTMENT,
            Self::Beacon => menu::BEACON,
            // 坐骑物品栏不在菜单注册表里，用 `mount_screen_open` 打开，不走这里。
            // Mount inventories are not in the menu registry; `mount_screen_open` opens them.
            Self::Mount(_) => -1,
        }
    }

    /// 打开时查锁：官方 `BaseContainerBlockEntity.createMenu` 的 `canOpen`（熔炉一类、
    /// 酿造台、合成器），和信标自己的 `createMenu`。
    ///
    /// Whether opening checks the lock: the `canOpen` in vanilla
    /// `BaseContainerBlockEntity.createMenu` (furnaces, brewing stands, crafters) and
    /// the beacon's own `createMenu`.
    fn lockable(self) -> bool {
        matches!(
            self,
            Self::Furnace
                | Self::BlastFurnace
                | Self::Smoker
                | Self::Brewing
                | Self::Crafter
                | Self::Beacon
        )
    }

    /// 标题用方块实体的自定义名：官方这几种的菜单标题是 `Nameable.getDisplayName`
    /// （附魔台在 `EnchantingTableBlock.getMenuProvider` 里取）。
    ///
    /// Whether the title is the block entity's custom name: these menus use vanilla
    /// `Nameable.getDisplayName` (the enchanting table takes it in
    /// `EnchantingTableBlock.getMenuProvider`).
    fn nameable(self) -> bool {
        self.lockable() || self == Self::Enchantment
    }

    fn title(self) -> &'static str {
        match self {
            Self::Crafting | Self::Inventory => "container.crafting",
            Self::Crafter => "container.crafter",
            Self::Furnace => "container.furnace",
            Self::BlastFurnace => "container.blast_furnace",
            Self::Smoker => "container.smoker",
            Self::Stonecutter => "container.stonecutter",
            Self::Smithing => "container.upgrade",
            Self::Brewing => "container.brewing",
            Self::Loom => "container.loom",
            Self::Grindstone => "container.grindstone_title",
            Self::Anvil => "container.repair",
            Self::Cartography => "container.cartography_table",
            Self::Enchantment => "container.enchant",
            Self::Beacon => "container.beacon",
            Self::Mount(_) => "",
        }
    }
}

#[derive(Clone)]
enum Outgoing {
    Content {
        state_id: i32,
        items: Vec<ItemStack>,
        carried: ItemStack,
    },
    Slot {
        state_id: i32,
        slot: i16,
        stack: ItemStack,
    },
    Data {
        id: i16,
        value: i16,
    },
    Carried(ItemStack),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Craft,
    CraftResult,
    /// 合成器的九格。禁用位在 `Station::data[0..9]` 里。
    ///
    /// A crafter's nine grid slots. The disabled bits live in `Station::data[0..9]`.
    CrafterGrid,
    /// 只显示产物的结果格，官方 `NonInteractiveResultSlot`。
    ///
    /// The read-only result preview, vanilla `NonInteractiveResultSlot`.
    CrafterResult,
    StoneInput,
    StoneResult,
    SmithInput,
    SmithResult,
    LoomBanner,
    LoomDye,
    LoomPattern,
    LoomResult,
    GrindInput,
    GrindResult,
    AnvilInput,
    AnvilResult,
    CartoMap,
    CartoAdditional,
    CartoResult,
    EnchantItem,
    EnchantLapis,
    /// 信标付款槽，官方 `BeaconMenu$PaymentSlot`（上限 1，只收 `#beacon_payment_items`）。
    ///
    /// Beacon payment slot (`BeaconMenu$PaymentSlot`, max stack 1, `#beacon_payment_items`).
    BeaconPayment,
    Machine,
    Armor(i32),
    /// 坐骑的鞍位和身体位（`ArmorSlot`）、箱子格（普通 `Slot`）。
    ///
    /// The mount's saddle and body slots (`ArmorSlot`) and chest slots (plain `Slot`).
    MountSaddle,
    MountBody,
    MountChest,
    Player,
}

enum MoveResult {
    /// 官方在清理格子之前 `return EMPTY`。`write_back` 时来源格的数量已经变了。
    ///
    /// Vanilla `return EMPTY` before the slot cleanup. `write_back` means the source count changed.
    Stop {
        write_back: bool,
    },
    Moved {
        crafted: bool,
    },
}

/// 一个工作台菜单的槽位、光标、数据槽和远程槽。
#[derive(Clone)]
pub(crate) struct Station {
    kind: Kind,
    pos: BlockPos,
    container_id: i32,
    slots: Vec<ItemStack>,
    /// 菜单里看不见的盔甲和副手。顺序是脚、腿、胸、头、副手。
    ///
    /// Armor and offhand hidden from this menu, in order: feet, legs, chest, head, offhand.
    hidden: [ItemStack; 5],
    carried: ItemStack,
    state_id: i32,
    remote_slots: Vec<RemoteSlot>,
    remote_carried: RemoteSlot,
    data: Vec<i32>,
    remote_data: Vec<i32>,
    quickcraft_status: i32,
    quickcraft_type: i32,
    quickcraft_slots: Vec<usize>,
    suppress: bool,
    // 预览按一次操作合并，中间结果不会单独分发。 / Coalesce intermediate previews within one action.
    preview: Preview,
    /// 插件上一次对预览的答复，材料没变就接着用，连着做的时候不会漏掉它。
    /// The last answer to a preview, kept while the ingredients stay the same kinds so that repeated
    /// crafting in one click does not slip past it.
    answer: Option<Box<Answer>>,
    /// 结果格里现在就是那份答复。 / The result slot currently shows that answer.
    answered: bool,
    creative: bool,
    /// 官方 `Player.experienceLevel`：附魔台 / 铁砧的等级判定和扣等级都读它。
    /// 重放题由 `ReplayWorld` 给；真实世界每次点击前从 `Player` 刷新。
    ///
    /// Official `Player.experienceLevel`: enchantment/anvil level checks and
    /// the level cost read it. Replays get it from `ReplayWorld`; a real world
    /// refreshes it from `Player` before every click.
    experience_level: i32,
    selected: u8,
    /// 本次点击要播的收纳袋音效，游戏层在点击结束后发出去。
    pub(crate) bundle_sounds: Vec<super::bundle::Sound>,
    /// 本次点击丢出菜单的物品堆，按丢出的先后排。真实世界在点击结束后逐堆生成物品实体。
    ///
    /// Stacks this click threw out of the menu, in throw order. A real world spawns
    /// one item entity per stack after the click.
    thrown: Vec<ItemStack>,
    /// 有人听 `CraftResult` 时才有。装箱：菜单每次点击要搬好几趟，平时别变大。
    /// Present only while `CraftResult` has listeners. Boxed because a click moves the menu around
    /// several times and it should not grow for everyone.
    taking: Option<Box<Taking>>,
    /// 切石机上次看到的输入物品。只比物品种类，不比数量。
    ///
    /// Last stonecutter input item. Compared by item id, not count.
    stone_input: ItemStack,
    recipes: RecipeSource,
    /// 锻造、熔炉和酿造菜单在构造时捕获槽位的配方属性集。
    /// Smithing, furnace and brewing menus capture slot properties at construction.
    slot_recipes: RecipeSource,
    stone_recipes: Vec<RecipeHandle>,
    /// 这一格走过 `setItem`。熔炉原料格会因此重算时间。
    ///
    /// This slot went through `setItem`. The furnace input slot recomputes cook time.
    machine_set: [bool; 5],
    /// 这一格只改了数量，不走 `setItem`。
    ///
    /// This slot only changed count, not through `setItem`.
    machine_content: [bool; 5],
    /// 这次点击要调用几次 `award_experience`。Shift 取出结果是两次。
    ///
    /// How many times this click calls `award_experience`. Shift-clicking the result is twice.
    furnace_awards: i32,
    /// 这次点击从酿造台药水格取走了几次带药水内容的物品（`PotionSlot.onTake` 的
    /// `BREWED_POTION`）。
    ///
    /// How many times this click took a stack with potion contents out of a brewing stand
    /// bottle slot (`BREWED_POTION` in `PotionSlot.onTake`).
    brewed_potions: i32,
    /// 官方结果格的 `removeCount`，`checkTakeAchievements` 用完清零。
    ///
    /// Official result slots' `removeCount`, reset by `checkTakeAchievements`.
    remove_count: i32,
    /// 这次点击要记的 `crafted` 统计 `(物品 ID, 数量)`，按发生顺序。
    ///
    /// The `crafted` awards of this click as `(item id, count)`, in order.
    crafted: Vec<(i32, i32)>,
    /// 官方结果容器 `ResultContainer.recipeUsed`：工作台、玩家 2×2、切石机、锻造台算出结果时
    /// 记下的配方，`awardUsedRecipes` 读它。
    ///
    /// Official `ResultContainer.recipeUsed`: the recipe the crafting table, the player 2×2,
    /// the stonecutter and the smithing table computed their result from, read by
    /// `awardUsedRecipes`.
    recipe_used: Option<RecipeHandle>,
    /// 这次点击里 `awardUsedRecipes` 的每一次调用：配方和那一刻的相关物品，按发生顺序。
    ///
    /// Each `awardUsedRecipes` call of this click: the recipe and the relevant items at that
    /// moment, in order.
    used_recipes: Vec<(RecipeHandle, Vec<ItemStack>)>,
    /// 织布机当前可选的旗帜图案，注册表 ID。
    ///
    /// Banner patterns the loom can select right now, as registry ids.
    patterns: Vec<i32>,
    /// 这次点击要结算的砂轮经验，还没从世界随机源取数。
    ///
    /// Grindstone experience totals for this click, before the world random draws.
    awards: Vec<i32>,
    /// 这次点击取出铁砧结果要扣的经验等级（创造模式是 0）。
    ///
    /// Experience levels to charge for the anvil result taken by this click
    /// (zero in creative mode).
    anvil_cost: i32,
    /// 菜单是在真实世界上打开的。重放不取砂轮的经验随机数。
    ///
    /// The menu was opened on a real world. Replays do not draw grindstone experience.
    in_world: bool,
    /// 重放题有可用的假世界（`access.execute` 会执行）。
    replay_world: bool,
    /// 重放题里每次成功附魔依次换出的新种子。
    replay_next_seeds: Vec<i32>,
    replay_seed_index: usize,
    /// 铁砧改名框里当前的名字。`None` 是还没发过 `rename_item`。
    ///
    /// The anvil name field. `None` means no `rename_item` has arrived.
    item_name: Option<String>,
    /// 铁砧的 `repairItemCountCost` 和 `onlyRenaming`，在 `createResult` 里算。
    ///
    /// The anvil's `repairItemCountCost` and `onlyRenaming`, computed by `createResult`.
    anvil_outcome: anvil::Outcome,
    /// 附魔台和铁砧自己的随机源，`LegacyRandomSource`。
    ///
    /// A menu-owned `LegacyRandomSource` for the enchanting table and anvil.
    menu_random: LegacyRandom,
    /// 固定重放题给出的书架数。
    /// The bookshelf count supplied by a fixed replay.
    replay_bookshelves: i32,
    /// 真菜单在一次容器点击内收到的 slotsChanged，恢复同步前按顺序处理。
    /// Live slotsChanged inputs to process in order with the world before resuming updates.
    enchantment_changes: Vec<ItemStack>,
    /// 重放题里假世界的地图比例和锁定状态；真实世界点击时由 `world_maps` 直接查 `Region.maps`。
    map_scale: i32,
    map_locked: bool,
    /// 真实世界制图台点击期间临时借入的 `Region.maps`，点击结束后立刻归还。
    ///
    /// Temporarily swapped-in `Region.maps` during a live cartography click.
    world_maps: Option<crate::map::MapStore>,
    crafter_maps: Option<std::sync::Arc<crate::map::MapStore>>,
    /// 官方制图台、切石机、织布机各自的 `lastSoundTime`：同一刻内多次取结果只播一次音效。
    /// 一个菜单只有一种，共用这一格。
    ///
    /// The `lastSoundTime` of the cartography table, stonecutter and loom menus: the take
    /// sound plays at most once per tick. A menu is only one of them, so they share it.
    last_take_sound_time: Option<i64>,
    /// 真实世界里取出铁砧/制图台/附魔台结果时要结算的世界效果。
    ///
    /// World effects to settle when an anvil, cartography, or enchantment result is taken in a real world.
    effects: Vec<WorldEffect>,
    packets: Vec<Outgoing>,
    /// 坐骑物品栏指向的生物，只有 [`Kind::Mount`] 有。
    ///
    /// The mob behind a mount inventory; only [`Kind::Mount`] has one.
    mount: Option<mount::Mount>,
    /// 官方 `CraftingMenu.placingRecipe`：工作台摆配方的时候不按格子变化重算结果，摆完带着
    /// 配方提示算一次。
    ///
    /// Official `CraftingMenu.placingRecipe`: while placing a recipe the crafting table does
    /// not recompute per slot change; it computes once with the recipe hint afterwards.
    placing_recipe: bool,
    /// `limited_crafting` 开着时玩家已知配方的一份拷贝：合成格只认这些配方（官方
    /// `RecipeCraftingHolder.setRecipeUsed(ServerPlayer, ...)`）。关着是 `None`。
    ///
    /// A copy of the player's known recipes while `limited_crafting` is on: the crafting grid
    /// only accepts these (official `RecipeCraftingHolder.setRecipeUsed(ServerPlayer, ...)`).
    /// `None` when the rule is off.
    limited: Option<crate::recipe_book::RecipeSet>,
}

/// 一次取出结果后世界线程要做的动作，顺序和官方 `onTake` 一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorldEffect {
    /// 铁砧：12% 损坏判定，以及 1029/1030 事件。
    Anvil,
    /// 制图台：取结果音效。
    Cartography,
    /// 附魔台：附魔音效（音调从 `level.random` 取）。
    Enchant,
    /// 锻造台：`levelEvent(1044)`。
    Smithing,
    /// 切石机：`ui.stonecutter.take_result`，同刻只放一次。
    Stonecutter,
    /// 织布机：`ui.loom.take_result`，同刻只放一次。
    Loom,
}

/// 一次点击里取成品的经过。 / The results one click takes.
#[derive(Clone, Default)]
struct Taking {
    takes: Vec<Take>,
    /// 插件换掉的成品，按取的次序；`None` 是照原样。 / Replaced results in take order, `None` as is.
    edits: Vec<Option<Swap>>,
    /// 结果格现在摆着的替换。 / The replacement now lying in the result slot.
    swapped: Option<Swap>,
}

/// 取走一份成品那一刻的样子。 / One result as it was taken.
#[derive(Clone)]
struct Take {
    event: mc_bamboo_plugin::abi::CraftResult,
    grid: Vec<ItemStack>,
    /// 没被 `CraftResult` 换过的。 / Before any `CraftResult` edit.
    raw: ItemStack,
    given: ItemStack,
}

#[derive(Clone)]
struct Swap {
    raw: ItemStack,
    result: ItemStack,
}

/// 插件对一次预览的答复。 / A plugin's answer to one preview.
#[derive(Clone)]
struct Answer {
    slot: usize,
    grid: Vec<ItemStack>,
    raw: ItemStack,
    /// 空的是拦下了。 / Empty when refused.
    result: ItemStack,
}

/// 数量不同也算一样。 / Counts may differ.
fn same_kinds(a: &[ItemStack], b: &[ItemStack]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(a, b)| a.is_empty() && b.is_empty() || a.is_same_item_same_components(b))
}

#[derive(Clone, Copy, Debug)]
enum Preview {
    Off,
    Watching,
    Pending(u8),
}

impl Preview {
    fn for_region(mask: mc_bamboo_plugin::HookMask) -> Self {
        if mask & (1 << mc_bamboo_plugin::abi::PREPARE_RESULT) != 0 {
            Self::Watching
        } else {
            Self::Off
        }
    }

    fn refresh(&mut self, slot: u8) {
        if !matches!(self, Self::Off) {
            *self = Self::Pending(slot);
        }
    }
}

impl Station {
    fn create(kind: Kind, container_id: i32, pos: BlockPos) -> Self {
        let len = kind.slot_count();
        let mut data = vec![0; kind.data_len()];
        if kind == Kind::Enchantment {
            enchantment::clear_offers(&mut data);
        }
        Self {
            kind,
            pos,
            container_id,
            slots: vec![ItemStack::empty(); len],
            hidden: std::array::from_fn(|_| ItemStack::empty()),
            carried: ItemStack::empty(),
            state_id: 0,
            remote_slots: vec![RemoteSlot::synchronized(); len],
            remote_carried: RemoteSlot::synchronized(),
            data,
            remote_data: vec![0; kind.data_len()],
            quickcraft_status: 0,
            quickcraft_type: 0,
            quickcraft_slots: Vec::new(),
            suppress: false,
            preview: Preview::Off,
            answer: None,
            answered: false,
            creative: false,
            experience_level: 0,
            selected: 0,
            bundle_sounds: Vec::new(),
            thrown: Vec::new(),
            taking: None,
            stone_input: ItemStack::empty(),
            recipes: RecipeSource::default(),
            slot_recipes: RecipeSource::default(),
            stone_recipes: Vec::new(),
            machine_set: [false; 5],
            machine_content: [false; 5],
            furnace_awards: 0,
            brewed_potions: 0,
            remove_count: 0,
            crafted: Vec::new(),
            recipe_used: None,
            used_recipes: Vec::new(),
            patterns: Vec::new(),
            awards: Vec::new(),
            in_world: false,
            replay_world: false,
            replay_next_seeds: Vec::new(),
            replay_seed_index: 0,
            item_name: None,
            anvil_outcome: anvil::Outcome::default(),
            anvil_cost: 0,
            menu_random: LegacyRandom::new(0),
            replay_bookshelves: 0,
            enchantment_changes: Vec::new(),
            map_scale: 0,
            map_locked: false,
            world_maps: None,
            crafter_maps: None,
            last_take_sound_time: None,
            effects: Vec::new(),
            packets: Vec::new(),
            mount: None,
            placing_recipe: false,
            limited: None,
        }
    }

    /// 坐骑物品栏背后的生物。 / The mob behind a mount inventory.
    pub(super) fn mounted(&self) -> Option<i32> {
        self.mount.as_ref().map(|mount| mount.entity)
    }

    fn open_recipes(&mut self, recipes: RecipeSource) {
        self.slot_recipes = recipes.clone();
        self.recipes = recipes;
    }

    pub(crate) fn reload_recipes(&mut self, recipes: RecipeSource) {
        self.recipes = recipes;
    }

    pub(crate) fn is_in_world_map_menu(&self) -> bool {
        self.in_world && matches!(self.kind, Kind::Cartography | Kind::Crafting)
    }

    fn from_player(player: &Player, mask: mc_bamboo_plugin::HookMask) -> Self {
        let mut station = Self::create(Kind::Inventory, 0, BlockPos::new(0, 0, 0));
        station.preview = Preview::for_region(mask);
        station.recipes = player.recipe_book.source.clone();
        station.creative = player.game_mode == GameMode::Creative;
        station.load_player(&player.inventory.slots, player.inventory.selected);
        station.state_id = player.inventory.state_id();
        station.carried = player.inventory_cursor.carried.clone();
        station
            .remote_slots
            .clone_from(&player.inventory_cursor.remote_slots);
        station.remote_carried = player.inventory_cursor.remote_carried.clone();
        station.quickcraft_status = player.inventory_cursor.quickcraft_status;
        station.quickcraft_type = player.inventory_cursor.quickcraft_type;
        station
            .quickcraft_slots
            .clone_from(&player.inventory_cursor.quickcraft_slots);
        station.recipe_used = player.inventory_cursor.recipe_used.clone();
        station.answer.clone_from(&player.inventory_cursor.answer);
        station
    }

    fn store_cursor(&self, cursor: &mut InventoryCursor) {
        cursor.recipe_used = self.recipe_used.clone();
        cursor.answer.clone_from(&self.answer);
        cursor.carried = self.carried.clone();
        cursor.remote_slots.clone_from(&self.remote_slots);
        cursor.remote_carried = self.remote_carried.clone();
        cursor.quickcraft_status = self.quickcraft_status;
        cursor.quickcraft_type = self.quickcraft_type;
        cursor.quickcraft_slots.clone_from(&self.quickcraft_slots);
        // 物品栏菜单刚按远程槽整体同步过（`broadcastChanges` 或 `sendAllDataToRemote`），
        // 标记过的槽也一并发出去了，不再等玩家 tick 重发。
        // The inventory menu has just synced every slot against its remote copy, marked
        // slots included, so the player tick must not send them again.
        cursor.pending_sync = 0;
    }

    fn load_player(&mut self, slots: &[ItemStack], selected: u8) {
        self.selected = selected;
        if self.kind == Kind::Inventory {
            self.slots.clone_from_slice(slots);
            return;
        }
        let start = self.kind.player_start();
        self.slots[start..start + 27].clone_from_slice(&slots[9..36]);
        self.slots[start + 27..start + 36].clone_from_slice(&slots[36..45]);
        self.hidden = [
            slots[8].clone(),
            slots[7].clone(),
            slots[6].clone(),
            slots[5].clone(),
            slots[45].clone(),
        ];
    }

    fn write_player(&self, inventory: &mut Inventory) {
        if self.kind == Kind::Inventory {
            inventory.slots.clone_from_slice(&self.slots);
            return;
        }
        let start = self.kind.player_start();
        inventory.slots[9..36].clone_from_slice(&self.slots[start..start + 27]);
        inventory.slots[36..45].clone_from_slice(&self.slots[start + 27..start + 36]);
        inventory.slots[8] = self.hidden[0].clone();
        inventory.slots[7] = self.hidden[1].clone();
        inventory.slots[6] = self.hidden[2].clone();
        inventory.slots[5] = self.hidden[3].clone();
        inventory.slots[45] = self.hidden[4].clone();
    }

    /// 菜单里的东西在 `pos` 的方块实体上：官方这几种的 `stillValid` 认方块实体，别的（工作台、
    /// 铁砧、附魔台、信标）只认方块。
    ///
    /// Whether the menu's contents live in the block entity at `pos`: vanilla's `stillValid` for
    /// these asks the block entity, while the others (crafting table, anvil, enchanting table,
    /// beacon) only ask the block.
    pub(crate) fn backed_by(&self, pos: BlockPos) -> bool {
        self.pos == pos
            && matches!(
                self.kind,
                Kind::Crafter | Kind::Furnace | Kind::BlastFurnace | Kind::Smoker | Kind::Brewing
            )
    }

    pub(crate) fn still_valid(&self, region: &Region, id: PlayerId) -> bool {
        if let Kind::Mount(_) = self.kind {
            return mount::still_valid(self, region, id);
        }
        let Some(player) = region.players.get(&id) else {
            return false;
        };
        let Some(state) = region.chunks.block(self.pos) else {
            return false;
        };
        if Kind::from_block(state) != Some(self.kind) {
            return false;
        }
        let eye = Vec3::new(
            player.position().x,
            player.position().y + player.eye_height(),
            player.position().z,
        );
        let range = player
            .attributes
            .value(mc_bamboo_data::registries::attribute::BLOCK_INTERACTION_RANGE)
            + CONTAINER_BUFFER;
        let x = f64::from(self.pos.x);
        let y = f64::from(self.pos.y);
        let z = f64::from(self.pos.z);
        Aabb::new(x, y, z, x + 1.0, y + 1.0, z + 1.0).distance_to_sqr(eye) < range * range
    }

    pub(super) fn valid_slot(&self, slot: i16) -> bool {
        let slot = i32::from(slot);
        slot == -1 || slot == -999 || slot < self.slots.len() as i32
    }

    fn bump(&mut self) -> i32 {
        self.state_id = (self.state_id + 1) & STATE_ID_MASK;
        self.state_id
    }

    fn role(&self, index: usize) -> Role {
        match self.kind {
            Kind::Inventory => match index {
                0 => Role::CraftResult,
                1..=4 => Role::Craft,
                5 => Role::Armor(4),
                6 => Role::Armor(3),
                7 => Role::Armor(2),
                8 => Role::Armor(1),
                _ => Role::Player,
            },
            Kind::Crafting => match index {
                0 => Role::CraftResult,
                1..=9 => Role::Craft,
                _ => Role::Player,
            },
            Kind::Crafter => match index {
                0..=8 => Role::CrafterGrid,
                9..=44 => Role::Player,
                _ => Role::CrafterResult,
            },
            Kind::Stonecutter => match index {
                0 => Role::StoneInput,
                1 => Role::StoneResult,
                _ => Role::Player,
            },
            Kind::Smithing => match index {
                0..=2 => Role::SmithInput,
                3 => Role::SmithResult,
                _ => Role::Player,
            },
            Kind::Loom => match index {
                0 => Role::LoomBanner,
                1 => Role::LoomDye,
                2 => Role::LoomPattern,
                3 => Role::LoomResult,
                _ => Role::Player,
            },
            Kind::Grindstone => match index {
                0 | 1 => Role::GrindInput,
                2 => Role::GrindResult,
                _ => Role::Player,
            },
            Kind::Anvil => match index {
                0 | 1 => Role::AnvilInput,
                2 => Role::AnvilResult,
                _ => Role::Player,
            },
            Kind::Cartography => match index {
                0 => Role::CartoMap,
                1 => Role::CartoAdditional,
                2 => Role::CartoResult,
                _ => Role::Player,
            },
            Kind::Enchantment => match index {
                0 => Role::EnchantItem,
                1 => Role::EnchantLapis,
                _ => Role::Player,
            },
            Kind::Beacon => match index {
                0 => Role::BeaconPayment,
                _ => Role::Player,
            },
            Kind::Mount(_) => match index {
                0 => Role::MountSaddle,
                1 => Role::MountBody,
                _ if index < self.kind.player_start() => Role::MountChest,
                _ => Role::Player,
            },
            Kind::Furnace | Kind::BlastFurnace | Kind::Smoker | Kind::Brewing => {
                if index < self.kind.machine_len() {
                    Role::Machine
                } else {
                    Role::Player
                }
            }
        }
    }

    fn takes_all(&self, index: usize) -> bool {
        matches!(
            self.role(index),
            Role::CraftResult
                | Role::StoneResult
                | Role::SmithResult
                | Role::AnvilResult
                | Role::CartoResult
        )
    }

    fn may_pickup(&self, index: usize) -> bool {
        // `ArmorSlot.mayPickup`：玩家的四个盔甲格和坐骑的鞍位、身体位（`HorseInventoryMenu`
        // 的两个匿名 `ArmorSlot`）里的东西带 `PREVENT_ARMOR_CHANGE`（绑定诅咒）时，
        // 非创造模式拿不下来。
        // `ArmorSlot.mayPickup`: outside creative, the player's armour slots and a mount's
        // saddle and body slots (`HorseInventoryMenu`'s anonymous `ArmorSlot`s) refuse to give
        // up a `PREVENT_ARMOR_CHANGE` (binding curse) item.
        if matches!(
            self.role(index),
            Role::Armor(_) | Role::MountSaddle | Role::MountBody
        ) && !self.creative
            && self.slots.get(index).is_some_and(|stack| {
                !stack.is_empty()
                    && mc_bamboo_blocks::entity::mob::equipment::has_prevent_armor_change(stack)
            })
        {
            return false;
        }
        if matches!(self.role(index), Role::CrafterResult) {
            // 合成器的结果格是 `NonInteractiveResultSlot`，根本取不出来。
            return false;
        }
        if self.kind == Kind::Anvil && matches!(self.role(index), Role::AnvilResult) {
            return anvil::may_pickup(
                self.data.first().copied().unwrap_or(0),
                self.creative,
                self.experience_level,
            );
        }
        true
    }

    fn may_place(&self, index: usize, stack: &ItemStack) -> bool {
        match self.role(index) {
            Role::CraftResult
            | Role::StoneResult
            | Role::SmithResult
            | Role::LoomResult
            | Role::GrindResult
            | Role::AnvilResult
            | Role::CartoResult
            | Role::CrafterResult => false,
            Role::CartoMap => cartography::is_map(stack),
            Role::CartoAdditional => cartography::is_additional(stack),
            Role::EnchantLapis => stack.item == items::LAPIS_LAZULI,
            Role::BeaconPayment => {
                mc_bamboo_blocks::state::item_is_tagged(stack.item, item_tags::BEACON_PAYMENT_ITEMS)
            }
            Role::CrafterGrid => self.data.get(index).copied().unwrap_or(0) != 1,
            Role::LoomBanner => loom::is_banner(stack),
            Role::LoomDye => loom::is_dye(stack),
            Role::LoomPattern => loom::is_pattern_item(stack),
            Role::GrindInput => grindstone::may_place(stack),
            Role::Armor(slot) => is_equippable_in_slot(stack, slot),
            Role::MountSaddle | Role::MountBody => self.mount_accepts(index, stack),
            Role::SmithInput => match index {
                0 => self
                    .slot_recipes
                    .accepts(RecipeProperty::SmithingTemplate, stack.item),
                1 => self
                    .slot_recipes
                    .accepts(RecipeProperty::SmithingBase, stack.item),
                _ => self
                    .slot_recipes
                    .accepts(RecipeProperty::SmithingAddition, stack.item),
            },
            Role::Machine => self.machine_may_place(index, stack),
            Role::Craft
            | Role::StoneInput
            | Role::Player
            | Role::AnvilInput
            | Role::EnchantItem
            | Role::MountChest => true,
        }
    }

    fn machine_may_place(&self, index: usize, stack: &ItemStack) -> bool {
        if self.kind.is_furnace() {
            return match index {
                2 => false,
                1 => is_cooking_fuel(stack) || stack.item == items::BUCKET,
                _ => true,
            };
        }
        match index {
            0..=2 => {
                self.slot_recipes
                    .accepts(RecipeProperty::BrewingInput, stack.item)
                    || self.recipes.brewing_tag_contains(stack.item)
            }
            3 => self
                .slot_recipes
                .accepts(RecipeProperty::BrewingReagent, stack.item),
            4 => is_brewing_fuel(stack),
            _ => true,
        }
    }

    fn slot_max(&self, index: usize, stack: &ItemStack) -> i32 {
        if (self.kind == Kind::Enchantment || self.kind == Kind::Beacon) && index == 0 {
            return 1;
        }
        let bucket_fuel = self.kind.is_furnace()
            && index == 1
            && !stack.is_empty()
            && stack.item == items::BUCKET;
        let potion = self.kind == Kind::Brewing && index < 3;
        let armor = matches!(
            self.role(index),
            Role::Armor(_) | Role::MountSaddle | Role::MountBody
        );
        let cap = if bucket_fuel || potion || armor {
            1
        } else {
            CONTAINER_STACK_LIMIT
        };
        cap.min(stack.max_stack_size())
    }

    fn limits_on_set(&self, index: usize) -> bool {
        matches!(
            self.role(index),
            Role::StoneInput
                | Role::SmithInput
                | Role::Machine
                | Role::AnvilInput
                | Role::CartoMap
                | Role::CartoAdditional
                | Role::EnchantItem
                | Role::EnchantLapis
                | Role::BeaconPayment
        )
    }

    fn allow_modification(&self, index: usize) -> bool {
        self.may_pickup(index) && self.may_place(index, &self.slots[index])
    }

    fn store(&mut self, index: usize, mut stack: ItemStack) {
        if stack.is_empty() {
            self.slots[index] = ItemStack::empty();
            return;
        }
        if self.limits_on_set(index) {
            let cap = if matches!(self.role(index), Role::BeaconPayment) {
                1
            } else {
                CONTAINER_STACK_LIMIT
            };
            let limit = cap.min(stack.max_stack_size());
            if stack.count > limit {
                stack.count = limit;
            }
        }
        self.slots[index] = stack;
    }

    fn set_by_player(&mut self, index: usize, stack: ItemStack) {
        let previous = self.slots[index].clone();
        self.store(index, stack);
        self.note_mount_equip(index, previous);
        self.on_set_item(index);
        self.on_set_changed(index);
    }

    fn write_changed(&mut self, index: usize, stack: ItemStack) {
        self.store(index, stack);
        self.on_set_changed(index);
    }

    fn on_set_item(&mut self, index: usize) {
        match self.role(index) {
            Role::Craft => self.refresh_craft(),
            Role::CrafterGrid => self.refresh_crafter_result(),
            Role::StoneInput => self.stone_changed(),
            Role::SmithInput => self.refresh_smithing(),
            Role::LoomBanner | Role::LoomDye | Role::LoomPattern => self.refresh_loom(),
            Role::GrindInput => self.refresh_grindstone(),
            Role::AnvilInput => self.refresh_anvil(),
            Role::CartoMap | Role::CartoAdditional => self.refresh_cartography(),
            Role::EnchantItem | Role::EnchantLapis => self.enchantment_slots_changed(),
            Role::Machine => self.mark_set(index),
            _ => {}
        }
    }

    fn on_set_changed(&mut self, index: usize) {
        match self.role(index) {
            Role::CrafterGrid => self.refresh_crafter_result(),
            Role::StoneInput => self.stone_changed(),
            Role::SmithInput => self.refresh_smithing(),
            Role::LoomBanner | Role::LoomDye | Role::LoomPattern => self.refresh_loom(),
            Role::GrindInput => self.refresh_grindstone(),
            Role::AnvilInput => self.refresh_anvil(),
            Role::CartoMap | Role::CartoAdditional => self.refresh_cartography(),
            Role::EnchantItem | Role::EnchantLapis => self.enchantment_slots_changed(),
            Role::Machine => self.mark_content(index),
            _ => {}
        }
    }

    fn mark_set(&mut self, index: usize) {
        if index < self.machine_set.len() {
            self.machine_set[index] = true;
        }
    }

    fn mark_content(&mut self, index: usize) {
        if index < self.machine_content.len() {
            self.machine_content[index] = true;
        }
    }

    fn is_craft_grid(&self, index: usize) -> bool {
        matches!(
            (self.kind, index),
            (Kind::Inventory, 1..=4) | (Kind::Crafting, 1..=9)
        )
    }

    fn remove_amount(&mut self, index: usize, amount: i32) -> ItemStack {
        self.count_removal(index, amount);
        if self.takes_all(index) {
            return std::mem::take(&mut self.slots[index]);
        }
        let taken = split(&mut self.slots[index], amount);
        if taken.is_empty() {
            return taken;
        }
        if self.is_craft_grid(index) {
            self.refresh_craft();
        } else {
            self.on_set_changed(index);
        }
        taken
    }

    fn try_remove(&mut self, index: usize, mut amount: i32, max_amount: i32) -> Option<ItemStack> {
        let current = self.slots[index].clone();
        if current.is_empty() || !self.may_pickup(index) {
            return None;
        }
        if !self.allow_modification(index) && max_amount < current.count {
            return None;
        }
        amount = amount.min(max_amount);
        if !self.takes_all(index) && amount <= 0 {
            return None;
        }
        let taken = self.remove_amount(index, amount);
        if taken.is_empty() {
            return None;
        }
        if self.slots[index].is_empty() {
            self.set_by_player(index, ItemStack::empty());
        }
        Some(taken)
    }

    fn safe_take(&mut self, index: usize, amount: i32, max_amount: i32) -> ItemStack {
        match self.try_remove(index, amount, max_amount) {
            Some(mut taken) => {
                self.on_take(index, &mut taken);
                taken
            }
            None => ItemStack::empty(),
        }
    }

    fn safe_insert(&mut self, index: usize, mut input: ItemStack, amount: i32) -> ItemStack {
        if input.is_empty() || !self.may_place(index, &input) {
            return input;
        }
        let slot_stack = self.slots[index].clone();
        let room = self.slot_max(index, &input) - slot_stack.count;
        let transferable = amount.min(input.count).min(room);
        if transferable <= 0 {
            return input;
        }
        if slot_stack.is_empty() {
            let placed = split(&mut input, transferable);
            self.set_by_player(index, placed);
        } else if slot_stack.is_same_item_same_components(&input) {
            input.count -= transferable;
            if input.count <= 0 {
                input = ItemStack::empty();
            }
            let mut grown = slot_stack;
            grown.count += transferable;
            self.set_by_player(index, grown);
        }
        input
    }

    fn click(&mut self, slot: i32, button: i32, input: ContainerInput) {
        self.suppress = true;
        self.lay_edit();
        self.do_click(slot, button, input);
        self.lift_edit();
        self.suppress = false;
    }

    fn do_click(&mut self, slot_index: i32, button: i32, input: ContainerInput) {
        if super::bundle::try_station_click(self, slot_index, button, input) {
            return;
        }
        if input == ContainerInput::QuickCraft {
            self.quick_craft(slot_index, button);
        } else if self.quickcraft_status != 0 {
            self.reset_quick_craft();
        } else if matches!(input, ContainerInput::Pickup | ContainerInput::QuickMove)
            && (button == 0 || button == 1)
        {
            self.pickup_or_quick_move(slot_index, button, input == ContainerInput::QuickMove);
        } else if input == ContainerInput::Swap && ((0..9).contains(&button) || button == 40) {
            self.swap_with(slot_index, button);
        } else if input == ContainerInput::Clone
            && self.creative
            && self.carried.is_empty()
            && slot_index >= 0
        {
            if let Some(index) = self.positive(slot_index) {
                self.clone_slot(index);
            }
        } else if input == ContainerInput::Throw && self.carried.is_empty() && slot_index >= 0 {
            if let Some(index) = self.positive(slot_index) {
                self.throw_slot(index, button);
            }
        } else if input == ContainerInput::PickupAll && slot_index >= 0 {
            self.pickup_all(slot_index, button);
        }
    }

    fn positive(&self, slot: i32) -> Option<usize> {
        usize::try_from(slot)
            .ok()
            .filter(|&index| index < self.slots.len())
    }

    fn pickup_or_quick_move(&mut self, slot_index: i32, button: i32, quick: bool) {
        if slot_index == -999 {
            if !self.carried.is_empty() {
                if button == 0 {
                    let carried = std::mem::take(&mut self.carried);
                    self.discard(carried);
                } else {
                    let dropped = split(&mut self.carried, 1);
                    self.discard(dropped);
                }
            }
            return;
        }
        let Some(index) = self.positive(slot_index) else {
            return;
        };
        if quick {
            if !self.may_pickup(index) {
                return;
            }
            let mut clicked = self.quick_move(index);
            while !clicked.is_empty()
                && self.slots[index].is_same_item(&clicked)
                && !self.unasked(index)
            {
                clicked = self.quick_move(index);
            }
        } else {
            self.pickup(index, button == 0);
        }
    }

    fn pickup(&mut self, index: usize, primary: bool) {
        let clicked = self.slots[index].clone();
        let carried = self.carried.clone();
        if clicked.is_empty() {
            if !carried.is_empty() {
                let amount = if primary { carried.count } else { 1 };
                self.carried = self.safe_insert(index, carried, amount);
            }
        } else if self.may_pickup(index) {
            if carried.is_empty() {
                let amount = if primary {
                    clicked.count
                } else {
                    (clicked.count + 1) / 2
                };
                if let Some(mut taken) = self.try_remove(index, amount, i32::MAX) {
                    self.on_take(index, &mut taken);
                    self.carried = taken;
                }
            } else if self.may_place(index, &carried) {
                if clicked.is_same_item_same_components(&carried) {
                    let amount = if primary { carried.count } else { 1 };
                    self.carried = self.safe_insert(index, carried, amount);
                } else if carried.count <= self.slot_max(index, &carried) {
                    self.carried = clicked;
                    self.set_by_player(index, carried);
                }
            } else if clicked.is_same_item_same_components(&carried) {
                let room = carried.max_stack_size() - carried.count;
                if let Some(mut taken) = self.try_remove(index, clicked.count, room) {
                    self.on_take(index, &mut taken);
                    self.carried.count += taken.count;
                }
            }
        }
        self.on_set_changed(index);
    }

    fn swap_with(&mut self, slot_index: i32, button: i32) {
        let Some(index) = self.positive(slot_index) else {
            return;
        };
        let official = button as usize;
        let mut source = self.official_get(official);
        let target = self.slots[index].clone();
        if source.is_empty() && target.is_empty() {
            return;
        }
        if source.is_empty() {
            if self.may_pickup(index) {
                let mut target = target;
                self.on_swap_craft(index, target.count);
                self.set_by_player(index, ItemStack::empty());
                self.on_take(index, &mut target);
                self.official_set(official, target);
            }
        } else if target.is_empty() {
            if self.may_place(index, &source) {
                let max = self.slot_max(index, &source);
                if source.count > max {
                    let placed = split(&mut source, max);
                    self.official_set(official, source);
                    self.set_by_player(index, placed);
                } else {
                    self.official_set(official, ItemStack::empty());
                    self.set_by_player(index, source);
                }
            }
        } else if self.may_pickup(index) && self.may_place(index, &source) {
            let max = self.slot_max(index, &source);
            if source.count > max {
                let placed = split(&mut source, max);
                self.official_set(official, source);
                self.set_by_player(index, placed);
                let mut target = target;
                self.on_take(index, &mut target);
                let mut leftover = target;
                if !self.inventory_add(&mut leftover) {
                    self.discard(leftover);
                }
            } else {
                let mut target = target;
                self.set_by_player(index, source);
                self.on_take(index, &mut target);
                self.official_set(official, target);
            }
        }
    }

    fn clone_slot(&mut self, index: usize) {
        let current = &self.slots[index];
        if current.is_empty() {
            return;
        }
        let mut cloned = copy_count(current, current.max_stack_size());
        if matches!(self.role(index), Role::CartoResult | Role::CraftResult) {
            self.post_process_map(&mut cloned);
        }
        self.carried = cloned;
    }

    fn throw_slot(&mut self, index: usize, button: i32) {
        let amount = if button == 0 {
            1
        } else {
            self.slots[index].count
        };
        let mut item = self.safe_take(index, amount, i32::MAX);
        self.discard(item.clone());
        if button == 1 {
            while !item.is_empty() && self.slots[index].is_same_item(&item) && !self.unasked(index)
            {
                item = self.safe_take(index, amount, i32::MAX);
                self.discard(item.clone());
            }
        }
    }

    fn pickup_all(&mut self, slot_index: i32, button: i32) {
        let Some(index) = self.positive(slot_index) else {
            return;
        };
        if self.carried.is_empty() || !self.slots[index].is_empty() {
            return;
        }
        let start: i64 = if button == 0 {
            0
        } else {
            self.slots.len() as i64 - 1
        };
        let step: i64 = if button == 0 { 1 } else { -1 };
        for pass in 0..2 {
            let mut cursor = start;
            while cursor >= 0
                && (cursor as usize) < self.slots.len()
                && self.carried.count < self.carried.max_stack_size()
            {
                let slot = cursor as usize;
                let item = self.slots[slot].clone();
                if !item.is_empty()
                    && self.can_quick_replace(slot, &self.carried, true)
                    && self.may_pickup(slot)
                    && !self.takes_all(slot)
                    && (pass != 0 || item.count != item.max_stack_size())
                {
                    let room = self.carried.max_stack_size() - self.carried.count;
                    let removed = self.safe_take(slot, item.count, room);
                    self.carried.count += removed.count;
                }
                cursor += step;
            }
        }
    }

    fn can_quick_replace(&self, index: usize, stack: &ItemStack, ignore_size: bool) -> bool {
        let target = &self.slots[index];
        if target.is_empty() {
            return true;
        }
        stack.is_same_item_same_components(target)
            && target.count + if ignore_size { 0 } else { stack.count } <= stack.max_stack_size()
    }

    fn reset_quick_craft(&mut self) {
        self.quickcraft_status = 0;
        self.quickcraft_slots.clear();
    }

    fn quick_craft(&mut self, slot_index: i32, button: i32) {
        let expected = self.quickcraft_status;
        let status = button & 3;
        self.quickcraft_status = status;
        if (expected != 1 || status != 2) && expected != status || self.carried.is_empty() {
            self.reset_quick_craft();
        } else if status == 0 {
            let kind = (button >> 2) & 3;
            self.quickcraft_type = kind;
            if kind == 0 || kind == 1 || (kind == 2 && self.creative) {
                self.quickcraft_status = 1;
                self.quickcraft_slots.clear();
            } else {
                self.reset_quick_craft();
            }
        } else if status == 1 {
            let Some(index) = self.positive(slot_index) else {
                return;
            };
            let carried = self.carried.clone();
            if self.can_quick_replace(index, &carried, true)
                && self.may_place(index, &carried)
                && (self.quickcraft_type == 2 || carried.count > self.quickcraft_slots.len() as i32)
                && !self.quickcraft_slots.contains(&index)
            {
                self.quickcraft_slots.push(index);
            }
        } else if status == 2 {
            self.finish_quick_craft();
        } else {
            self.reset_quick_craft();
        }
    }

    fn finish_quick_craft(&mut self) {
        if self.quickcraft_slots.is_empty() {
            self.reset_quick_craft();
            return;
        }
        if self.quickcraft_slots.len() == 1 {
            let index = self.quickcraft_slots[0];
            let button = self.quickcraft_type;
            self.reset_quick_craft();
            self.do_click(index as i32, button, ContainerInput::Pickup);
            return;
        }
        let mut source = self.carried.clone();
        if source.is_empty() {
            self.reset_quick_craft();
            return;
        }
        let size = self.quickcraft_slots.len();
        let mut remaining = self.carried.count;
        let slots = self.quickcraft_slots.clone();
        for index in slots {
            let carried = self.carried.clone();
            if self.can_quick_replace(index, &carried, true)
                && self.may_place(index, &carried)
                && (self.quickcraft_type == 2 || carried.count >= size as i32)
            {
                let carry = if self.slots[index].is_empty() {
                    0
                } else {
                    self.slots[index].count
                };
                let max_size = source.max_stack_size().min(self.slot_max(index, &source));
                let new_count =
                    (place_count(size, self.quickcraft_type, &source) + carry).min(max_size);
                remaining -= new_count - carry;
                self.set_by_player(index, copy_count(&source, new_count));
            }
        }
        source.count = remaining;
        self.carried = normalize(source);
        self.reset_quick_craft();
    }

    fn quick_move(&mut self, index: usize) -> ItemStack {
        let clicked = self.slots[index].clone();
        if clicked.is_empty() {
            return ItemStack::empty();
        }
        let mut stack = clicked.clone();
        let crafted = match self.route(index, &mut stack, &clicked) {
            MoveResult::Stop { write_back } => {
                if write_back {
                    self.slots[index] = normalize(stack);
                }
                return ItemStack::empty();
            }
            MoveResult::Moved { crafted } => crafted,
        };
        if crafted {
            self.on_quick_craft(index, &stack, &clicked);
        }
        if stack.is_empty() {
            self.set_by_player(index, ItemStack::empty());
            if self.kind == Kind::Stonecutter {
                self.on_set_changed(index);
            }
        } else {
            self.write_changed(index, stack.clone());
        }
        if stack.count == clicked.count {
            return ItemStack::empty();
        }
        let mut taken = if self.kind == Kind::Brewing {
            clicked.clone()
        } else {
            stack.clone()
        };
        self.record_result(index, &clicked);
        self.apply_take(index, &mut taken);
        // 插件听着时成品可能是它给的，数量也可能放不下，剩下的掉出来，不能没了。
        // With a plugin listening the result may be its own and larger than what fits; the rest
        // drops instead of vanishing.
        let edited = self.result_index() == Some(index)
            && (self.taking.is_some() || !matches!(self.preview, Preview::Off));
        if edited || self.drops_remainder(index) {
            self.discard(stack);
        }
        if self.kind == Kind::Stonecutter {
            self.broadcast();
        }
        clicked
    }

    fn drops_remainder(&self, index: usize) -> bool {
        matches!(
            (self.kind, index),
            (Kind::Inventory | Kind::Crafting, 0) | (Kind::Stonecutter, 1)
        )
    }

    fn route(&mut self, index: usize, stack: &mut ItemStack, clicked: &ItemStack) -> MoveResult {
        match self.kind {
            Kind::Inventory => self.route_inventory(index, stack, clicked),
            Kind::Crafting => self.route_crafting(index, stack),
            Kind::Crafter => self.route_crafter(index, stack),
            Kind::Stonecutter => self.route_stone(index, stack),
            Kind::Smithing => self.route_smithing(index, stack),
            Kind::Furnace | Kind::BlastFurnace | Kind::Smoker => self.route_furnace(index, stack),
            Kind::Brewing => self.route_brewing(index, stack, clicked),
            Kind::Loom => self.route_loom(index, stack),
            Kind::Grindstone => self.route_grindstone(index, stack),
            Kind::Anvil => self.route_combiner(index, stack),
            Kind::Cartography => self.route_cartography(index, stack),
            Kind::Enchantment => self.route_enchantment(index, stack),
            Kind::Beacon => self.route_beacon(index, stack),
            Kind::Mount(_) => self.route_mount(index, stack),
        }
    }

    /// `ItemCombinerMenu.quickMoveStack`：铁砧的两个输入 + 结果格。
    fn route_combiner(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index == 2 {
            return Self::moved_or_stop(self.move_items(stack, 3, 39, true), true);
        }
        if index < 2 {
            return Self::moved_or_stop(self.move_items(stack, 3, 39, false), false);
        }
        if (3..39).contains(&index) && !stack.is_empty() {
            if self.move_items(stack, 0, 2, false) {
                return MoveResult::Moved { crafted: false };
            }
            if (3..30).contains(&index) {
                return Self::moved_or_stop(self.move_items(stack, 30, 39, false), false);
            }
            if (30..39).contains(&index) {
                return Self::moved_or_stop(self.move_items(stack, 3, 30, false), false);
            }
        }
        MoveResult::Moved { crafted: false }
    }

    /// `CartographyTableMenu.quickMoveStack`。
    fn route_cartography(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index == 2 {
            // 官方 `CartographyTableMenu.quickMoveStack` 在 `moveItemStackTo` 之前调
            // `stack.getItem().onCraftedBy(stack, player)`，让搬进背包的地图已经去掉
            // `MAP_POST_PROCESSING` 并换上新的 `map_id`（不会错误叠到旧图上）。
            // 若带后处理且背包已满没有空格，跳过分配避免白耗一个 `map_id`。
            if self.world_maps.is_some()
                && cartography::has_post_processing(stack)
                && !(3..39).any(|slot| self.slots[slot].is_empty())
            {
                return MoveResult::Stop { write_back: false };
            }
            self.post_process_map(stack);
            return Self::moved_or_stop(self.move_items(stack, 3, 39, true), true);
        }
        if index == 0 || index == 1 {
            return Self::moved_or_stop(self.move_items(stack, 3, 39, false), false);
        }
        if cartography::has_map_id(stack) {
            return Self::moved_or_stop(self.move_items(stack, 0, 1, false), false);
        }
        if cartography::is_additional(stack) {
            return Self::moved_or_stop(self.move_items(stack, 1, 2, false), false);
        }
        if (3..30).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 30, 39, false), false);
        }
        if (30..39).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 3, 30, false), false);
        }
        MoveResult::Moved { crafted: false }
    }

    /// `EnchantmentMenu.quickMoveStack`。
    ///
    /// 玩家格里的物品只可能进青金石格或第一格（一次一个），官方不做背包和快捷栏互换。
    fn route_enchantment(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index == 0 || index == 1 {
            return Self::moved_or_stop(self.move_items(stack, 2, 38, true), false);
        }
        if stack.item == items::LAPIS_LAZULI {
            return Self::moved_or_stop(self.move_items(stack, 1, 2, true), false);
        }
        if self.slots[0].is_empty() && self.may_place(0, stack) {
            let mut one = stack.clone();
            one.count = 1;
            stack.count -= 1;
            self.set_by_player(0, one);
            if stack.count <= 0 {
                *stack = ItemStack::empty();
            }
            return MoveResult::Moved { crafted: false };
        }
        MoveResult::Stop { write_back: false }
    }

    /// `BeaconMenu.quickMoveStack`：只有单个合法付款物品才会 Shift 进槽 0，其余在背包和快捷栏之间搬。
    ///
    /// `BeaconMenu.quickMoveStack`: only a single valid payment item moves into slot 0;
    /// everything else shuffles between main inventory and hotbar.
    fn route_beacon(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index == 0 {
            return Self::moved_or_stop(self.move_items(stack, 1, 37, true), true);
        }
        if self.slots[0].is_empty() && self.may_place(0, stack) && stack.count == 1 {
            return Self::moved_or_stop(self.move_items(stack, 0, 1, false), false);
        }
        if (1..28).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 28, 37, false), false);
        }
        if (28..37).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 1, 28, false), false);
        }
        Self::moved_or_stop(self.move_items(stack, 1, 37, false), false)
    }

    fn route_inventory(
        &mut self,
        index: usize,
        stack: &mut ItemStack,
        clicked: &ItemStack,
    ) -> MoveResult {
        let eq = equipment_slot_for_item(clicked);
        if index == 0 {
            return Self::moved_or_stop(self.move_items(stack, 9, 45, true), true);
        }
        if (1..9).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 9, 45, false), false);
        }
        if (SLOT_FEET..=4).contains(&eq) && self.slots[(9 - eq) as usize].is_empty() {
            let pos = (9 - eq) as usize;
            return Self::moved_or_stop(self.move_items(stack, pos, pos + 1, false), false);
        }
        if eq == SLOT_OFFHAND && self.slots[45].is_empty() {
            return Self::moved_or_stop(self.move_items(stack, 45, 46, false), false);
        }
        if (9..36).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 36, 45, false), false);
        }
        if (36..45).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 9, 36, false), false);
        }
        Self::moved_or_stop(self.move_items(stack, 9, 45, false), false)
    }

    fn route_crafting(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index == 0 {
            // 官方 `CraftingMenu.quickMoveStack` 在 `moveItemStackTo` 前调 `Item.onCraftedBy`
            // → `MapItem.onCraftedPostProcess`。若带后处理且背包无空格，跳过分配避免白耗 ID。
            if self.world_maps.is_some()
                && cartography::has_post_processing(stack)
                && !(10..46).any(|slot| self.slots[slot].is_empty())
            {
                return MoveResult::Stop { write_back: false };
            }
            self.post_process_map(stack);
            return Self::moved_or_stop(self.move_items(stack, 10, 46, true), true);
        }
        if (10..46).contains(&index) {
            if self.move_items(stack, 1, 10, false) {
                return MoveResult::Moved { crafted: false };
            }
            if index < 37 {
                return Self::moved_or_stop(self.move_items(stack, 37, 46, false), false);
            }
            return Self::moved_or_stop(self.move_items(stack, 10, 37, false), false);
        }
        Self::moved_or_stop(self.move_items(stack, 10, 46, false), false)
    }

    /// 官方 `CrafterMenu.quickMoveStack`：九格往玩家 36 格送，其余往九格送。
    /// 结果格（45）`mayPickup` 为假，`doClick` 根本不会走到这里。
    ///
    /// `CrafterMenu.quickMoveStack`: the nine grid slots move into the player's 36 slots and
    /// everything else moves into the grid. The result slot (45) has `mayPickup` false, so
    /// `doClick` never reaches this path for it.
    fn route_crafter(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index < 9 {
            return Self::moved_or_stop(self.move_items(stack, 9, 45, true), false);
        }
        Self::moved_or_stop(self.move_items(stack, 0, 9, false), false)
    }

    fn route_stone(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index == 1 {
            return Self::moved_or_stop(self.move_items(stack, 2, 38, true), true);
        }
        if index == 0 {
            return Self::moved_or_stop(self.move_items(stack, 2, 38, false), false);
        }
        if !stack.is_empty()
            && self
                .recipes
                .accepts(RecipeProperty::Stonecutter, stack.item)
        {
            return Self::moved_or_stop(self.move_items(stack, 0, 1, false), false);
        }
        if (2..29).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 29, 38, false), false);
        }
        if (29..38).contains(&index) && !self.move_items(stack, 2, 29, false) {
            return MoveResult::Stop { write_back: false };
        }
        MoveResult::Moved { crafted: false }
    }

    fn route_smithing(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index == 3 {
            return Self::moved_or_stop(self.move_items(stack, 4, 40, true), true);
        }
        if index < 3 {
            return Self::moved_or_stop(self.move_items(stack, 4, 40, false), false);
        }
        if self.can_move_into_inputs(stack) && (4..40).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 0, 3, false), false);
        }
        if (4..31).contains(&index) {
            return Self::moved_or_stop(self.move_items(stack, 31, 40, false), false);
        }
        if (31..40).contains(&index) && !self.move_items(stack, 4, 31, false) {
            return MoveResult::Stop { write_back: false };
        }
        MoveResult::Moved { crafted: false }
    }

    fn route_furnace(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        let Some(kind) = self.kind.cooking() else {
            return MoveResult::Stop { write_back: false };
        };
        if index == 2 {
            return Self::moved_or_stop(self.move_items(stack, 3, 39, true), true);
        }
        if index != 0 && index != 1 {
            if !stack.is_empty() && self.slot_recipes.accepts(kind.into(), stack.item) {
                return Self::moved_or_stop(self.move_items(stack, 0, 1, false), false);
            }
            if is_cooking_fuel(stack) {
                return Self::moved_or_stop(self.move_items(stack, 1, 2, false), false);
            }
            if (3..30).contains(&index) {
                return Self::moved_or_stop(self.move_items(stack, 30, 39, false), false);
            }
            if (30..39).contains(&index) && !self.move_items(stack, 3, 30, false) {
                return MoveResult::Stop { write_back: false };
            }
            return MoveResult::Moved { crafted: false };
        }
        Self::moved_or_stop(self.move_items(stack, 3, 39, false), false)
    }

    fn route_brewing(
        &mut self,
        index: usize,
        stack: &mut ItemStack,
        clicked: &ItemStack,
    ) -> MoveResult {
        let machine_slot = index <= 2 || index == 3 || index == 4;
        if !machine_slot {
            if self.may_place(4, clicked) {
                if self.move_items(stack, 4, 5, false) {
                    return MoveResult::Stop { write_back: true };
                }
                if self.may_place(3, stack) && !self.move_items(stack, 3, 4, false) {
                    return MoveResult::Stop { write_back: true };
                }
                return MoveResult::Moved { crafted: false };
            }
            if self.may_place(3, stack) {
                return Self::moved_or_stop(self.move_items(stack, 3, 4, false), false);
            }
            if self.recipes.brewing_input(clicked.item) {
                return Self::moved_or_stop(self.move_items(stack, 0, 3, false), false);
            }
            if (5..32).contains(&index) {
                return Self::moved_or_stop(self.move_items(stack, 32, 41, false), false);
            }
            if (32..41).contains(&index) {
                return Self::moved_or_stop(self.move_items(stack, 5, 32, false), false);
            }
            return Self::moved_or_stop(self.move_items(stack, 5, 41, false), false);
        }
        Self::moved_or_stop(self.move_items(stack, 5, 41, true), true)
    }

    fn moved_or_stop(moved: bool, crafted: bool) -> MoveResult {
        if moved {
            MoveResult::Moved { crafted }
        } else {
            MoveResult::Stop { write_back: false }
        }
    }

    fn can_move_into_inputs(&self, stack: &ItemStack) -> bool {
        if self
            .slot_recipes
            .accepts(RecipeProperty::SmithingTemplate, stack.item)
            && self.slots[0].is_empty()
        {
            return true;
        }
        if self
            .slot_recipes
            .accepts(RecipeProperty::SmithingBase, stack.item)
            && self.slots[1].is_empty()
        {
            return true;
        }
        self.slot_recipes
            .accepts(RecipeProperty::SmithingAddition, stack.item)
            && self.slots[2].is_empty()
    }

    fn move_items(
        &mut self,
        stack: &mut ItemStack,
        start: usize,
        end: usize,
        backwards: bool,
    ) -> bool {
        let mut changed = false;
        if stack.is_stackable() {
            let mut dest = if backwards {
                end as i64 - 1
            } else {
                start as i64
            };
            while !stack.is_empty() && in_range(dest, start, end, backwards) {
                let index = dest as usize;
                let target = self.slots[index].clone();
                if !target.is_empty() && stack.is_same_item_same_components(&target) {
                    let max = self.slot_max(index, &target);
                    let total = target.count + stack.count;
                    if total <= max {
                        *stack = ItemStack::empty();
                        let mut merged = target;
                        merged.count = total;
                        self.write_changed(index, merged);
                        changed = true;
                    } else if target.count < max {
                        let added = max - target.count;
                        stack.count -= added;
                        if stack.count <= 0 {
                            *stack = ItemStack::empty();
                        }
                        let mut merged = target;
                        merged.count = max;
                        self.write_changed(index, merged);
                        changed = true;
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
                if self.slots[index].is_empty() && self.may_place(index, stack) {
                    let amount = stack.count.min(self.slot_max(index, stack));
                    let taken = split(stack, amount);
                    self.set_by_player(index, taken);
                    changed = true;
                    break;
                }
                dest += if backwards { -1 } else { 1 };
            }
        }
        changed
    }

    fn on_quick_craft(&mut self, index: usize, picked: &ItemStack, original: &ItemStack) {
        let count = original.count - picked.count;
        if count <= 0 {
            return;
        }
        self.quick_craft_stats(index, original, count);
        if self.kind.is_furnace() && index == 2 {
            self.furnace_awards += 1;
        }
    }

    /// 要问插件的成品格，熔炉和酿造台没有。 / The result slot plugins are asked about, if any.
    fn result_index(&self) -> Option<usize> {
        match self.kind {
            Kind::Inventory | Kind::Crafting => Some(0),
            Kind::Stonecutter => Some(1),
            Kind::Smithing | Kind::Loom => Some(3),
            Kind::Grindstone | Kind::Anvil | Kind::Cartography => Some(2),
            _ => None,
        }
    }

    /// `event_grid` 看到的材料格。 / The ingredient cells `event_grid` reads.
    fn ingredients(&self) -> &[ItemStack] {
        match (self.kind, self.result_index()) {
            (Kind::Inventory, _) => &self.slots[1..5],
            (Kind::Crafting, _) => &self.slots[1..10],
            (_, Some(result)) => &self.slots[..result],
            (_, None) => &[],
        }
    }

    /// 玩家点的时候能变的储物格：熔炉、酿造台、合成器和坐骑。
    /// Storage a click may change: furnaces, brewing stands, crafters and mounts.
    fn storage(&self) -> &[ItemStack] {
        match self.kind {
            Kind::Crafter => &self.slots[..9],
            Kind::Mount(_) => &self.slots[..self.kind.player_start()],
            _ => &self.slots[..self.kind.machine_len()],
        }
    }

    /// 结果格又算过一次，插件还没看过。 / The result was recomputed and no plugin has seen it.
    fn unasked(&self, index: usize) -> bool {
        !self.answered
            && matches!(self.preview, Preview::Pending(slot) if usize::from(slot) == index)
    }

    /// 结果格刚算好：材料和原样的成品都没变时换成插件上次的答复。
    /// The result was just computed; the last answer stands while ingredients and result agree.
    fn reuse_answer(&mut self, slot: usize) {
        self.answered = false;
        if matches!(self.preview, Preview::Off) {
            return;
        }
        if let Some(answer) = &self.answer
            && answer.slot == slot
            && answer.raw.matches(&self.slots[slot])
            && same_kinds(&answer.grid, self.ingredients())
        {
            self.slots[slot] = answer.result.clone();
            self.answered = true;
        }
    }

    fn record_result(&mut self, index: usize, stack: &ItemStack) {
        if self.taking.is_none() || self.result_index() != Some(index) {
            return;
        }
        let raw = self
            .taking
            .as_mut()
            .and_then(|taking| taking.swapped.take())
            .map_or_else(|| stack.clone(), |swap| swap.raw);
        let take = Take {
            event: mc_bamboo_plugin::abi::CraftResult {
                container: self.container_id,
                menu_type: self.kind.menu_type(),
                slot: index as i32,
                item: raw.item,
                count: raw.count,
                ..Default::default()
            },
            grid: self.ingredients().to_vec(),
            raw,
            given: stack.clone(),
        };
        if let Some(taking) = &mut self.taking {
            taking.takes.push(take);
        }
    }

    /// 把下一次要取的成品换成插件给的。还没问到的那几次先照上一次的答复猜，问到不一样再重来。
    /// Lay out the plugin's version of the next result. Takes not asked about yet assume the last
    /// answer and are redone when it turns out different.
    fn lay_edit(&mut self) {
        let index = self.result_index();
        let Some(taking) = &mut self.taking else {
            return;
        };
        taking.swapped = None;
        let Some(index) = index else {
            return;
        };
        if let Some(Some(swap)) = taking.edits.get(taking.takes.len()).or(taking.edits.last())
            && swap.raw.matches(&self.slots[index])
        {
            self.slots[index] = swap.result.clone();
            taking.swapped = Some(swap.clone());
        }
    }

    /// 点完还没取走的换回原样。 / Put back a replacement nobody took.
    fn lift_edit(&mut self) {
        if let Some(taking) = &mut self.taking
            && let Some(swap) = taking.swapped.take()
            && let Some(index) = self.result_index()
            && self.slots[index].matches(&swap.result)
        {
            self.slots[index] = swap.raw;
        }
    }

    /// 在副本上点一次，逐份问 `CraftResult`；插件换了哪一份，就带着它从头再点一遍，直到每一份给
    /// 出去的都和答复一样。拦下或清空任何一份就整次都不算，返回 `None`。
    ///
    /// Click on a copy and ask `CraftResult` about each result taken. A replaced one redoes the
    /// click with it in place, until everything handed out matches the answers. Refusing or
    /// clearing any of them undoes the click: `None`.
    fn click_asking(
        &self,
        local: &Option<Box<crate::plugin::IslandPlugins>>,
        now: i64,
        player: &Player,
        packet: &ClickPacket,
    ) -> Option<Self> {
        let run = |edits: &[Option<Swap>]| {
            let mut proposed = self.clone();
            proposed.taking = Some(Box::new(Taking {
                edits: edits.to_vec(),
                ..Taking::default()
            }));
            proposed.click(
                i32::from(packet.slot),
                i32::from(packet.button),
                packet.input,
            );
            let takes = proposed.taking.take().map_or_else(Vec::new, |t| t.takes);
            (proposed, takes)
        };
        let mut edits = Vec::new();
        let (mut proposed, mut takes) = run(&edits);
        while let Some(take) = takes.get(edits.len()) {
            let mut result = take.raw.clone();
            let refused = crate::plugin::craft_result(
                local,
                now,
                player,
                take.event,
                &take.grid,
                &mut result,
            );
            if refused || result.is_empty() {
                return None;
            }
            let as_given = result.matches(&take.given);
            let raw = take.raw.clone();
            edits.push((!result.matches(&raw)).then_some(Swap { raw, result }));
            if !as_given {
                (proposed, takes) = run(&edits);
            }
        }
        Some(proposed)
    }

    #[cold]
    #[inline(never)]
    fn finish_preview(
        &mut self,
        local: &Option<Box<crate::plugin::IslandPlugins>>,
        now: i64,
        player: &Player,
    ) {
        let Preview::Pending(slot) = self.preview else {
            return;
        };
        self.preview = Preview::Watching;
        let index = usize::from(slot);
        // 照着上次答复摆出来的，问的时候还是给原样的。
        // A slot filled from the last answer is asked about with the original again.
        let raw = match &self.answer {
            Some(answer) if self.answered => answer.raw.clone(),
            _ => self.slots[index].clone(),
        };
        self.answered = false;
        if raw.is_empty() {
            self.answer = None;
            return;
        }
        let carto = self.kind == Kind::Cartography;
        let event = mc_bamboo_plugin::abi::PrepareResult {
            container: self.container_id,
            menu_type: self.kind.menu_type(),
            slot: i32::from(slot),
            item: raw.item,
            count: raw.count,
            cost: if self.kind == Kind::Anvil {
                self.data[0]
            } else {
                0
            },
            addition: if carto { self.slots[1].item } else { 0 },
            map_id: if carto {
                crate::map::stack_map_id(&self.slots[0]).unwrap_or(-1)
            } else {
                -1
            },
            recipe: mc_bamboo_plugin::abi::Str::borrowed(
                self.recipe_used
                    .as_ref()
                    .map_or("", |recipe| recipe.get().id),
            ),
            ..Default::default()
        };
        let grid = self.ingredients().to_vec();
        let mut result = raw.clone();
        if crate::plugin::prepare_result(local, now, player, event, &grid, &mut result) {
            result = ItemStack::empty();
        }
        let shown = result.matches(&self.slots[index]);
        self.slots[index] = result.clone();
        if result.is_empty() {
            self.recipe_used = None;
            if self.kind == Kind::Anvil {
                self.data[0] = 0;
            }
        }
        self.answer = Some(Box::new(Answer {
            slot: index,
            grid,
            raw,
            result,
        }));
        if !shown {
            // 合成和改名可能已排入结果包。 / Crafting and renaming may have queued a result packet.
            self.packets.clear();
            self.send_all();
        }
    }

    fn on_take(&mut self, index: usize, taken: &mut ItemStack) {
        self.record_result(index, taken);
        self.apply_take(index, taken);
    }

    fn apply_take(&mut self, index: usize, taken: &mut ItemStack) {
        self.settle_take(index, taken);
        self.lay_edit();
    }

    fn settle_take(&mut self, index: usize, taken: &mut ItemStack) {
        self.take_stats(index, taken);
        match self.role(index) {
            Role::CraftResult => self.take_craft_result(taken),
            Role::StoneResult => self.take_stone_result(),
            Role::SmithResult => self.take_smith_result(),
            Role::LoomResult => self.take_loom_result(),
            Role::GrindResult => self.take_grindstone_result(),
            Role::AnvilResult => self.take_anvil_result(),
            Role::CartoResult => self.take_cartography_result(taken),
            Role::Machine if self.kind.is_furnace() && index == 2 => self.furnace_awards += 1,
            // `BrewingStandMenu$PotionSlot.onTake`：取走的那堆有 `POTION_CONTENTS` 就触发。
            // `BrewingStandMenu$PotionSlot.onTake` triggers for a stack with `POTION_CONTENTS`.
            Role::Machine
                if self.kind == Kind::Brewing && index < 3 && has_potion_contents(taken) =>
            {
                self.brewed_potions += 1;
            }
            _ => {}
        }
    }

    fn grid_width(&self) -> usize {
        match self.kind {
            Kind::Inventory => 2,
            Kind::Crafting => 3,
            _ => 0,
        }
    }

    /// 官方 `CrafterMenu.refreshRecipeResult`：结果格只是显示，不推 state id，
    /// 等下一次 `broadcastChanges` 才发给客户端（`ResultContainer` 没有 listener）。
    ///
    /// `CrafterMenu.refreshRecipeResult`: the result slot is display only. It does not bump the
    /// state id; `ResultContainer` has no listener, so the next `broadcastChanges` sends it.
    fn refresh_crafter_result(&mut self) {
        if self.kind != Kind::Crafter {
            return;
        }
        self.slots[45] = mc_bamboo_blocks::crafter::potential_result_with(
            &self.recipes,
            &self.slots[..9],
            |id| self.crafter_maps.as_ref()?.get(id).map(|map| map.scale),
        );
    }

    fn find_craft_recipe(&self, input: &CraftingInput) -> Option<RecipeHandle> {
        self.find_craft_recipe_hinted(input, None)
    }

    fn find_craft_recipe_hinted(
        &self,
        input: &CraftingInput,
        hint: Option<&RecipeHandle>,
    ) -> Option<RecipeHandle> {
        if let Some(maps) = self.world_maps.as_ref() {
            let ctx = CraftingContext::new(input, |map_id| maps.get(map_id).map(|d| d.scale));
            self.recipes.find(RecipeType::Crafting, &ctx, hint)
        } else {
            self.recipes.find(RecipeType::Crafting, input, hint)
        }
    }

    /// 官方 `RecipeCraftingHolder.setRecipeUsed(ServerPlayer, ...)` 的判断：特殊配方、规则关着、
    /// 或者玩家学过这个配方才算数。
    ///
    /// The check of official `RecipeCraftingHolder.setRecipeUsed(ServerPlayer, ...)`: special
    /// recipes, the rule being off, or a recipe the player knows.
    fn may_use_recipe(&self, recipe: &Recipe) -> bool {
        let Some(known) = &self.limited else {
            return true;
        };
        crate::recipe_book::is_special(recipe)
            || self
                .recipes
                .manager()
                .index_of(recipe)
                .is_some_and(|index| known.contains(index))
    }

    fn refresh_craft(&mut self) {
        // 官方 `CraftingMenu.slotsChanged`：摆配方的时候不算。
        // Official `CraftingMenu.slotsChanged`: skipped while placing a recipe.
        if self.placing_recipe && self.kind == Kind::Crafting {
            return;
        }
        self.refresh_craft_hinted(None);
    }

    /// 官方 `CraftingMenu.slotChangedCraftingGrid`，`hint` 是摆好的配方。
    ///
    /// Official `CraftingMenu.slotChangedCraftingGrid`; `hint` is the recipe just placed.
    fn refresh_craft_hinted(&mut self, hint: Option<&RecipeHandle>) {
        self.preview.refresh(0);
        let width = self.grid_width();
        let len = width * width;
        let grid = self.slots[1..1 + len].to_vec();
        let input = CraftingInput::of(width, width, &grid);
        // 官方 `slotChangedCraftingGrid` 只在找到配方、并且 `setRecipeUsed` 认了它时才记下，
        // 没找到不清；`limited_crafting` 不认的配方产物是空的。
        // Vanilla `slotChangedCraftingGrid` records the recipe only when one matches and
        // `setRecipeUsed` accepts it; no match leaves it alone, and a recipe
        // `limited_crafting` rejects yields nothing.
        let recipe = self
            .find_craft_recipe_hinted(&input, hint)
            .filter(|recipe| self.may_use_recipe(recipe.get()));
        let result = recipe
            .as_ref()
            .and_then(|recipe| assemble(recipe.get(), input.slots()))
            .map(normalize)
            .unwrap_or_else(ItemStack::empty);
        if recipe.is_some() {
            self.recipe_used = recipe;
        }
        self.slots[0] = result;
        self.reuse_answer(0);
        let result = self.slots[0].clone();
        self.remote_slots[0].force(&result);
        let state_id = self.bump();
        self.packets.push(Outgoing::Slot {
            state_id,
            slot: 0,
            stack: result,
        });
    }

    fn take_craft_result(&mut self, taken: &mut ItemStack) {
        let width = self.grid_width();
        let len = width * width;
        let grid = self.slots[1..1 + len].to_vec();
        let positioned = CraftingInput::of_positioned(width, width, &grid);
        let recipe = self.find_craft_recipe(&positioned.input);
        self.post_process_map(taken);
        let remaining = match recipe {
            Some(recipe) => remaining_items(recipe.get(), positioned.input.slots()),
            None => positioned.input.slots().to_vec(),
        };
        let cropped_width = positioned.input.width();
        for y in 0..positioned.input.height() {
            for x in 0..cropped_width {
                let slot = 1 + x + positioned.left + (y + positioned.top) * width;
                let mut item = self.slots[slot].clone();
                if !item.is_empty() {
                    self.remove_amount(slot, 1);
                    item = self.slots[slot].clone();
                }
                let mut replacement = remaining
                    .get(x + y * cropped_width)
                    .cloned()
                    .unwrap_or_else(ItemStack::empty);
                if replacement.is_empty() {
                    continue;
                }
                if item.is_empty() {
                    self.set_by_player(slot, replacement);
                } else if item.is_same_item_same_components(&replacement) {
                    replacement.count += item.count;
                    self.set_by_player(slot, replacement);
                } else if !self.inventory_add(&mut replacement) {
                    self.discard(replacement);
                }
            }
        }
    }

    fn stone_changed(&mut self) {
        let input = self.slots[0].clone();
        if input.is_same_item(&self.stone_input) {
            return;
        }
        self.stone_input = input.clone();
        if let Some(slot) = self.data.first_mut() {
            *slot = -1;
        }
        self.slots[1] = ItemStack::empty();
        self.stone_recipes = if input.is_empty() {
            Vec::new()
        } else {
            self.recipes.stonecutting(input.item)
        };
    }

    fn setup_stone_result(&mut self, index: i32) {
        // 官方 `setupResultSlot`：编号有效时 `setRecipeUsed(recipe)`，否则 `setRecipeUsed(null)`。
        // Vanilla `setupResultSlot`: `setRecipeUsed(recipe)` for a valid index,
        // `setRecipeUsed(null)` otherwise.
        self.recipe_used = usize::try_from(index)
            .ok()
            .and_then(|index| self.stone_recipes.get(index).cloned());
        let result = self
            .recipe_used
            .as_ref()
            .and_then(|recipe| assemble(recipe.get(), std::slice::from_ref(&self.slots[0])))
            .map(normalize)
            .unwrap_or_else(ItemStack::empty);
        self.slots[1] = result;
        self.broadcast();
    }

    fn take_stone_result(&mut self) {
        let removed = self.remove_amount(0, 1);
        if !removed.is_empty() {
            let index = self.data.first().copied().unwrap_or(-1);
            self.setup_stone_result(index);
        }
        if self.in_world {
            self.effects.push(WorldEffect::Stonecutter);
        }
    }

    /// 按钮选结果。切石机和当前编号相同就拒绝，编号越界也返回真。
    /// 织布机越界返回假，同一个编号再点一次仍然成立。
    ///
    /// Selects a result. The stonecutter rejects the current index and still returns true when the
    /// index is out of range. The loom returns false out of range, and clicking the same index
    /// again still succeeds.
    #[cold]
    #[inline(never)]
    fn rejects_selection(&self, region: &mut Region, id: PlayerId, button: i32) -> bool {
        use mc_bamboo_plugin::abi;
        let Ok(index) = usize::try_from(button) else {
            return false;
        };
        match self.kind {
            Kind::Stonecutter
                if region.hook_mask & (1 << abi::STONECUTTER_SELECT) != 0
                    && self.data.first() != Some(&button) =>
            {
                self.stone_recipes.get(index).is_some_and(|recipe| {
                    crate::plugin::stonecutter_select(
                        region,
                        id,
                        self.pos,
                        button,
                        self.slots[0].item,
                        recipe.get().id,
                    )
                })
            }
            Kind::Loom if region.hook_mask & (1 << abi::LOOM_SELECT) != 0 => {
                self.patterns.get(index).is_some_and(|&pattern| {
                    crate::plugin::loom_select(
                        region,
                        id,
                        self.pos,
                        button,
                        pattern,
                        self.slots[0].item,
                        self.slots[1].item,
                    )
                })
            }
            _ => false,
        }
    }

    fn click_button(&mut self, button: i32) -> bool {
        if self.kind == Kind::Loom {
            return self.click_loom(button);
        }
        if self.kind == Kind::Enchantment {
            if !self.can_click_enchantment(button) {
                return false;
            }
            if self.replay_world {
                let list = self.enchantment_selection(button);
                if !list.is_empty() {
                    let seed = self
                        .replay_next_seeds
                        .get(self.replay_seed_index)
                        .copied()
                        .unwrap_or(self.data[enchantment::SEED_SLOT]);
                    self.click_enchantment(button, seed, &list, None);
                    self.replay_seed_index += 1;
                    self.experience_level = (self.experience_level - (button + 1)).max(0);
                }
            }
            return true;
        }
        if self.kind != Kind::Stonecutter {
            return false;
        }
        let current = self.data.first().copied().unwrap_or(0);
        if current == button {
            return false;
        }
        if button >= 0 && (button as usize) < self.stone_recipes.len() {
            self.data[0] = button;
            self.setup_stone_result(button);
        }
        true
    }

    fn refresh_smithing(&mut self) {
        self.preview.refresh(3);
        self.broadcast();
        let template = self.slots[0].clone();
        let base = self.slots[1].clone();
        let addition = self.slots[2].clone();
        let input = SmithingInput::new(template.clone(), base.clone(), addition.clone());
        // 官方 `createResult`：找到配方就 `setRecipeUsed(recipe)`，否则 `setRecipeUsed(null)`。
        // Vanilla `createResult`: `setRecipeUsed(recipe)` on a match, `setRecipeUsed(null)`
        // otherwise.
        self.recipe_used = self.recipes.find(RecipeType::Smithing, &input, None);
        let result = self
            .recipe_used
            .as_ref()
            .and_then(|recipe| assemble(recipe.get(), &[template, base, addition]))
            .map(normalize)
            .unwrap_or_else(ItemStack::empty);
        self.slots[3] = result;
        self.reuse_answer(3);
        let error = !self.slots[0].is_empty()
            && !self.slots[1].is_empty()
            && !self.slots[2].is_empty()
            && self.slots[3].is_empty();
        if let Some(slot) = self.data.first_mut() {
            *slot = i32::from(error);
        }
    }

    fn take_smith_result(&mut self) {
        for index in 0..3 {
            self.shrink_input(index);
        }
        if self.in_world {
            self.effects.push(WorldEffect::Smithing);
        }
    }

    fn shrink_input(&mut self, index: usize) {
        let mut stack = self.slots[index].clone();
        if stack.is_empty() {
            return;
        }
        stack.count -= 1;
        self.set_by_player(index, normalize(stack));
    }

    /// 官方 `LoomMenu.quickMoveStack`。
    ///
    /// Vanilla `LoomMenu.quickMoveStack`.
    fn route_loom(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index == 3 {
            return Self::moved_or_stop(self.move_items(stack, 4, 40, true), true);
        }
        if index != 0 && index != 1 && index != 2 {
            if loom::is_banner(stack) {
                return Self::moved_or_stop(self.move_items(stack, 0, 1, false), false);
            }
            if loom::is_dye(stack) {
                return Self::moved_or_stop(self.move_items(stack, 1, 2, false), false);
            }
            if loom::is_pattern_item(stack) {
                return Self::moved_or_stop(self.move_items(stack, 2, 3, false), false);
            }
            if (4..31).contains(&index) {
                return Self::moved_or_stop(self.move_items(stack, 31, 40, false), false);
            }
            if (31..40).contains(&index) && !self.move_items(stack, 4, 31, false) {
                return MoveResult::Stop { write_back: false };
            }
            return MoveResult::Moved { crafted: false };
        }
        Self::moved_or_stop(self.move_items(stack, 4, 40, false), false)
    }

    /// 官方 `GrindstoneMenu.quickMoveStack`。
    ///
    /// Vanilla `GrindstoneMenu.quickMoveStack`.
    fn route_grindstone(&mut self, index: usize, stack: &mut ItemStack) -> MoveResult {
        if index == 2 {
            return Self::moved_or_stop(self.move_items(stack, 3, 39, true), true);
        }
        if index != 0 && index != 1 {
            if !self.slots[0].is_empty() && !self.slots[1].is_empty() {
                if (3..30).contains(&index) {
                    return Self::moved_or_stop(self.move_items(stack, 30, 39, false), false);
                }
                if (30..39).contains(&index) && !self.move_items(stack, 3, 30, false) {
                    return MoveResult::Stop { write_back: false };
                }
                return MoveResult::Moved { crafted: false };
            }
            return Self::moved_or_stop(self.move_items(stack, 0, 2, false), false);
        }
        Self::moved_or_stop(self.move_items(stack, 3, 39, false), false)
    }

    /// 官方 `LoomMenu.slotsChanged`。两边输入都空着时不 `broadcastChanges`。
    ///
    /// Vanilla `LoomMenu.slotsChanged`. It does not call `broadcastChanges` when either input is empty.
    fn refresh_loom(&mut self) {
        let banner = self.slots[0].clone();
        let dye = self.slots[1].clone();
        let pattern_item = self.slots[2].clone();
        if banner.is_empty() || dye.is_empty() {
            self.slots[3] = ItemStack::empty();
            self.patterns.clear();
            self.set_loom_index(-1);
            return;
        }
        let selected = self.data.first().copied().unwrap_or(0);
        let valid = selected >= 0 && (selected as usize) < self.patterns.len();
        let previous = self.patterns.clone();
        self.patterns = loom::selectable(&pattern_item);
        let display = if self.patterns.len() == 1 {
            self.set_loom_index(0);
            self.patterns.first().copied()
        } else if !valid {
            self.set_loom_index(-1);
            None
        } else {
            let selected_id = previous[selected as usize];
            match self.patterns.iter().position(|id| *id == selected_id) {
                Some(index) => {
                    self.set_loom_index(index as i32);
                    Some(selected_id)
                }
                None => {
                    self.set_loom_index(-1);
                    None
                }
            }
        };
        match display {
            Some(_) if loom::layer_count(&banner) >= loom::MAX_LAYERS => {
                self.set_loom_index(-1);
                self.slots[3] = ItemStack::empty();
            }
            Some(pattern) => self.setup_loom_result(pattern),
            None => self.slots[3] = ItemStack::empty(),
        }
        self.broadcast();
    }

    fn setup_loom_result(&mut self, pattern: i32) {
        let result = loom::with_layer(&self.slots[0], &self.slots[1], pattern);
        if !result.matches(&self.slots[3]) {
            self.slots[3] = result;
        }
    }

    fn set_loom_index(&mut self, index: i32) {
        if let Some(slot) = self.data.first_mut() {
            *slot = index;
        }
    }

    /// 官方 `LoomMenu.clickMenuButton`。层数上限在 `slotsChanged`，不在这里。
    ///
    /// Vanilla `LoomMenu.clickMenuButton`. The layer cap lives in `slotsChanged`, not here.
    fn click_loom(&mut self, button: i32) -> bool {
        if button < 0 || button as usize >= self.patterns.len() {
            return false;
        }
        let pattern = self.patterns[button as usize];
        self.set_loom_index(button);
        self.setup_loom_result(pattern);
        true
    }

    fn take_loom_result(&mut self) {
        self.shrink_input(0);
        self.shrink_input(1);
        if self.slots[0].is_empty() || self.slots[1].is_empty() {
            self.set_loom_index(-1);
        }
        if self.in_world {
            self.effects.push(WorldEffect::Loom);
        }
    }

    /// 官方 `GrindstoneMenu.createResult`。
    ///
    /// Vanilla `GrindstoneMenu.createResult`.
    fn refresh_grindstone(&mut self) {
        self.preview.refresh(2);
        self.slots[2] = grindstone::compute(&self.slots[0], &self.slots[1]);
        self.reuse_answer(2);
        self.broadcast();
    }

    fn take_grindstone_result(&mut self) {
        let amount = grindstone::experience_sum(&self.slots[0], &self.slots[1]);
        if self.in_world {
            self.awards.push(amount);
        }
        self.set_by_player(0, ItemStack::empty());
        self.set_by_player(1, ItemStack::empty());
    }

    /// `AnvilMenu.createResult` 加末尾的 `broadcastChanges`。
    fn refresh_anvil(&mut self) {
        self.preview.refresh(2);
        let mut result = ItemStack::empty();
        let outcome = anvil::create_result(
            &self.slots[0],
            &self.slots[1],
            self.item_name.as_deref(),
            self.creative,
            &mut result,
        );
        self.slots[2] = result;
        self.reuse_answer(2);
        self.anvil_outcome = outcome;
        if let Some(slot) = self.data.first_mut() {
            *slot = outcome.cost;
        }
        self.broadcast();
    }

    /// `AnvilMenu.onTake`。
    fn take_anvil_result(&mut self) {
        let outcome = self.anvil_outcome;
        let cost = self.data.first().copied().unwrap_or(0);
        if outcome.repair_item_count_cost > 0 {
            let mut additional = self.slots[1].clone();
            if !additional.is_empty() && additional.count > outcome.repair_item_count_cost {
                additional.count -= outcome.repair_item_count_cost;
                self.set_by_player(1, additional);
            } else {
                self.set_by_player(1, ItemStack::empty());
            }
        } else if !outcome.only_renaming {
            self.set_by_player(1, ItemStack::empty());
        }
        if let Some(slot) = self.data.first_mut() {
            *slot = 0;
        }
        self.set_by_player(0, ItemStack::empty());
        if self.in_world {
            self.effects.push(WorldEffect::Anvil);
            // 官方 `AnvilMenu.onTake` 只在非创造模式扣 `cost` 级。
            // Official `AnvilMenu.onTake` charges `cost` levels outside creative.
            if !self.creative {
                self.anvil_cost = cost;
            }
        }
    }

    /// `AnvilMenu.setItemName`：先改结果槽的组件，再重算结果。
    fn set_item_name(&mut self, name: &str) -> bool {
        let Some(filtered) = anvil::validate_name(name) else {
            return false;
        };
        if self.item_name.as_deref() == Some(filtered.as_str()) {
            return false;
        }
        self.item_name = Some(filtered.clone());
        if !self.slots[2].is_empty() {
            anvil::apply_name_to_result(&mut self.slots[2], &filtered);
        }
        self.refresh_anvil();
        true
    }

    /// `CartographyTableMenu.slotsChanged`。
    ///
    /// 官方在 `access.execute` 里查地图存档；找不到地图数据时整个 lambda 直接 return（不碰结果格）。
    /// 真实世界直接查 `world_maps`（`Region.maps`），重放则由假世界给出比例和锁定状态。
    fn refresh_cartography(&mut self) {
        let map = self.slots[0].clone();
        let additional = self.slots[1].clone();
        let old = self.slots[2].clone();
        if !old.is_empty() && (map.is_empty() || additional.is_empty()) {
            self.slots[2] = ItemStack::empty();
        } else if !map.is_empty() && !additional.is_empty() {
            if let Some(maps) = self.world_maps.as_ref() {
                if let Some(map_id) = crate::map::stack_map_id(&map)
                    && let Some(data) = maps.get(map_id)
                {
                    self.slots[2] = cartography::result(
                        &map,
                        &additional,
                        &old,
                        i32::from(data.scale),
                        data.locked,
                    );
                }
            } else if self.replay_world {
                self.slots[2] =
                    cartography::result(&map, &additional, &old, self.map_scale, self.map_locked);
            }
        }
        if !matches!(self.preview, Preview::Off) && !self.slots[2].matches(&old) {
            self.preview.refresh(2);
            self.reuse_answer(2);
        }
        self.broadcast();
    }

    /// 真实世界里执行官方 `MapItem.onCraftedPostProcess`（放大 / 锁定分配新 `map_id`）。
    fn post_process_map(&mut self, stack: &mut ItemStack) {
        if let Some(maps) = self.world_maps.as_mut() {
            cartography::post_process_map(stack, maps);
        }
    }

    /// `CartographyTableMenu$5.onTake`：两个输入各减一、对取出物跑后处理，然后放音效。
    fn take_cartography_result(&mut self, taken: &mut ItemStack) {
        self.shrink_input(0);
        self.shrink_input(1);
        self.post_process_map(taken);
        if self.in_world {
            self.effects.push(WorldEffect::Cartography);
        }
    }

    /// `EnchantmentMenu.slotsChanged`。
    fn enchantment_slots_changed(&mut self) {
        let stack = self.slots[0].clone();
        if self.in_world {
            self.enchantment_changes.push(stack);
        } else {
            self.refresh_enchantment(&stack, None);
        }
    }

    /// 每次通知都在当前世界重新查找书架。容器点击期间的世界方块保持不变。
    /// Each notification scans the current world. Blocks stay unchanged during a menu click.
    fn refresh_enchantment(&mut self, stack: &ItemStack, chunks: Option<&ChunkStore>) {
        if stack.is_empty() || !enchantment::is_enchantable(stack) {
            enchantment::clear_offers(&mut self.data);
            return;
        }
        let bookshelves = if let Some(chunks) = chunks {
            enchantment::bookshelf_count(|pos| chunks.block(pos), self.pos)
        } else if self.replay_world {
            self.replay_bookshelves
        } else {
            return;
        };
        enchantment::refresh(&self.menu_random, &mut self.data, stack, bookshelves);
        self.broadcast();
    }

    fn can_click_enchantment(&self, button: i32) -> bool {
        enchantment::can_click(
            button,
            &self.data,
            &self.slots[0],
            &self.slots[1],
            self.creative,
            self.experience_level,
        )
    }

    fn enchantment_selection(&self, button: i32) -> Vec<enchantment::Instance> {
        enchantment::set_option_seed(&self.menu_random, self.data[enchantment::SEED_SLOT], button);
        enchantment::select(
            &self.menu_random,
            &self.slots[0],
            button,
            self.data[button as usize],
        )
    }

    /// `EnchantmentMenu.clickMenuButton` 的 `access.execute` 部分。
    fn click_enchantment(
        &mut self,
        button: i32,
        seed: i32,
        list: &[enchantment::Instance],
        chunks: Option<&ChunkStore>,
    ) {
        if self.slots[0].item == items::BOOK {
            self.slots[0] = enchantment::transmute_book(&self.slots[0]);
            self.refresh_current_enchantment(chunks);
        }
        enchantment::enchant(&mut self.slots[0], list);
        if !self.creative && !self.slots[1].is_empty() {
            self.slots[1].count -= button + 1;
        }
        if self.slots[1].is_empty() {
            self.slots[1] = ItemStack::empty();
            self.refresh_current_enchantment(chunks);
        }
        // 官方显式 setChanged，然后写入 onEnchantmentPerformed 换出的种子再刷新。
        // Vanilla explicitly calls setChanged, then refreshes again with the new player seed.
        self.refresh_current_enchantment(chunks);
        self.data[enchantment::SEED_SLOT] = seed;
        self.refresh_current_enchantment(chunks);
        if self.in_world {
            self.effects.push(WorldEffect::Enchant);
        }
    }

    fn refresh_current_enchantment(&mut self, chunks: Option<&ChunkStore>) {
        self.refresh_enchantment(&self.slots[0].clone(), chunks);
    }

    fn official_get(&self, official: usize) -> ItemStack {
        match self.cell(official) {
            Cell::Menu(index) => self.slots[index].clone(),
            Cell::Hidden(index) => self.hidden[index].clone(),
        }
    }

    fn official_set(&mut self, official: usize, stack: ItemStack) {
        match self.cell(official) {
            Cell::Menu(index) => self.slots[index] = normalize(stack),
            Cell::Hidden(index) => self.hidden[index] = normalize(stack),
        }
    }

    fn cell(&self, official: usize) -> Cell {
        if self.kind == Kind::Inventory {
            let index = match official {
                0..=8 => 36 + official,
                9..=35 => official,
                36 => 8,
                37 => 7,
                38 => 6,
                39 => 5,
                _ => 45,
            };
            return Cell::Menu(index);
        }
        let start = self.kind.player_start();
        match official {
            0..=8 => Cell::Menu(start + 27 + official),
            9..=35 => Cell::Menu(start + official - 9),
            36..=40 => Cell::Hidden(official - 36),
            _ => Cell::Hidden(4),
        }
    }

    fn inventory_add(&mut self, stack: &mut ItemStack) -> bool {
        if stack.is_empty() {
            return false;
        }
        if stack_is_damaged(stack) {
            match self.free_slot() {
                Some(slot) => {
                    self.official_set(slot, std::mem::take(stack));
                    true
                }
                None if self.creative => {
                    *stack = ItemStack::empty();
                    true
                }
                None => false,
            }
        } else {
            let mut last;
            loop {
                last = stack.count;
                stack.count = self.add_resource(stack);
                *stack = normalize(stack.clone());
                if stack.is_empty() || stack.count >= last {
                    break;
                }
            }
            if stack.count == last && self.creative {
                *stack = ItemStack::empty();
                return true;
            }
            stack.count < last
        }
    }

    fn add_resource(&mut self, stack: &ItemStack) -> i32 {
        let slot = self.remaining_slot(stack).or_else(|| self.free_slot());
        match slot {
            Some(slot) => self.add_resource_to(slot, stack),
            None => stack.count,
        }
    }

    fn add_resource_to(&mut self, official: usize, stack: &ItemStack) -> i32 {
        let mut current = self.official_get(official);
        // 空格按进来的物品算上限。数量是 0 的副本在我们这里算空，不能拿它的上限。
        // An empty slot uses the incoming item's limit. A zero-count copy counts as empty here,
        // so its own limit cannot be used.
        let limit = if current.is_empty() {
            CONTAINER_STACK_LIMIT.min(stack.max_stack_size())
        } else {
            inventory_limit(&current)
        };
        let have = if current.is_empty() { 0 } else { current.count };
        let room = limit - have;
        let to_add = stack.count.min(room);
        if to_add <= 0 {
            return stack.count;
        }
        if current.is_empty() {
            current = stack.clone();
            current.count = to_add;
        } else {
            current.count += to_add;
        }
        self.official_set(official, normalize(current));
        stack.count - to_add
    }

    fn remaining_slot(&self, incoming: &ItemStack) -> Option<usize> {
        let selected = usize::from(self.selected);
        if self.has_room(selected, incoming) {
            return Some(selected);
        }
        if self.has_room(40, incoming) {
            return Some(40);
        }
        (0..36).find(|&slot| self.has_room(slot, incoming))
    }

    fn has_room(&self, official: usize, incoming: &ItemStack) -> bool {
        let slot = self.official_get(official);
        !slot.is_empty()
            && incoming.is_same_item_same_components(&slot)
            && slot.is_stackable()
            && slot.count < inventory_limit(&slot)
    }

    fn free_slot(&self) -> Option<usize> {
        (0..36).find(|&slot| self.official_get(slot).is_empty())
    }

    fn discard(&mut self, stack: ItemStack) {
        // 官方 `player.drop(stack, ...)`。菜单自己够不着世界，先记下来，点击结束后由调用方
        // 生成物品实体。重放题没有世界，记下的物品堆没人取。
        // Vanilla `player.drop(stack, ...)`. The menu cannot reach the world, so the stack
        // is recorded and the caller spawns the item entity after the click. Replays have
        // no world and never take the recorded stacks.
        if !stack.is_empty() {
            self.thrown.push(stack);
        }
    }

    fn broadcast(&mut self) {
        if self.suppress {
            return;
        }
        for index in 0..self.slots.len() {
            let current = self.slots[index].clone();
            if !self.remote_slots[index].matches(&current) {
                self.remote_slots[index].force(&current);
                let state_id = self.bump();
                self.packets.push(Outgoing::Slot {
                    state_id,
                    slot: index as i16,
                    stack: current,
                });
            }
        }
        if !self.remote_carried.matches(&self.carried) {
            let carried = self.carried.clone();
            self.remote_carried.force(&carried);
            self.packets.push(Outgoing::Carried(carried));
        }
        for (id, value) in self.data.iter().copied().enumerate() {
            if self.remote_data[id] != value {
                self.remote_data[id] = value;
                self.packets.push(Outgoing::Data {
                    id: id as i16,
                    value: value as i16,
                });
            }
        }
    }

    fn send_all(&mut self) {
        for (index, stack) in self.slots.iter().enumerate() {
            self.remote_slots[index].force(stack);
        }
        self.remote_carried.force(&self.carried);
        self.remote_data.clone_from(&self.data);
        let state_id = self.bump();
        self.packets.push(Outgoing::Content {
            state_id,
            items: self.slots.clone(),
            carried: self.carried.clone(),
        });
        for (id, value) in self.data.iter().copied().enumerate() {
            self.packets.push(Outgoing::Data {
                id: id as i16,
                value: value as i16,
            });
        }
    }

    fn receive(&mut self, slot: i16, hash: HashedStack) {
        if let Ok(index) = usize::try_from(slot)
            && index < self.remote_slots.len()
        {
            self.remote_slots[index].receive(hash);
        }
    }

    pub(super) fn grids_to_return(&mut self) -> Vec<ItemStack> {
        let range = match self.kind {
            Kind::Crafting => 1..10,
            Kind::Stonecutter => 0..1,
            Kind::Smithing => 0..3,
            Kind::Loom => 0..3,
            Kind::Grindstone => 0..2,
            Kind::Anvil | Kind::Cartography => 0..2,
            Kind::Enchantment => 0..2,
            _ => 0..0,
        };
        range
            .map(|index| std::mem::take(&mut self.slots[index]))
            .collect()
    }

    /// 重放用的打开：材料已经放进格子，这里只做一次 `sendAllDataToRemote`。
    ///
    /// Opens a replay. Ingredients are already in the grid; this is the one `sendAllDataToRemote`.
    pub(crate) fn replay_open(&mut self) -> StationSnapshot {
        self.send_all();
        self.replay_view()
    }

    /// 收纳袋点击用的只读槽位。
    pub(crate) fn has_slot(&self, index: usize) -> bool {
        index < self.slots.len()
    }

    pub(crate) fn slot_item(&self, index: usize) -> ItemStack {
        self.slots[index].clone()
    }

    pub(crate) fn carried(&self) -> &ItemStack {
        &self.carried
    }

    pub(crate) fn set_carried(&mut self, stack: ItemStack) {
        self.carried = stack;
    }

    pub(crate) fn set_slot(&mut self, index: usize, stack: ItemStack) {
        self.set_by_player(index, stack);
    }

    /// 收纳袋从槽里取物品用的 `Slot.safeTake`：带 `mayPickup`、整堆限制和 `onTake`。
    ///
    /// `Slot.safeTake` for a bundle taking from a slot, with `mayPickup`, the
    /// whole-stack rule and `onTake`.
    pub(crate) fn safe_take_item(
        &mut self,
        index: usize,
        amount: i32,
        max_amount: i32,
    ) -> ItemStack {
        self.safe_take(index, amount, max_amount)
    }

    pub(crate) fn may_place_item(&self, index: usize, stack: &ItemStack) -> bool {
        self.may_place(index, stack)
    }

    pub(crate) fn safe_insert_item(
        &mut self,
        index: usize,
        stack: ItemStack,
        amount: i32,
    ) -> ItemStack {
        self.safe_insert(index, stack, amount)
    }

    pub(crate) fn note_bundle_sound(&mut self, kind: super::bundle::Sound) {
        self.bundle_sounds.push(kind);
    }

    /// 和菜单 oracle 一样的点击：压住同步、点、光标按空的收回来、再 `broadcastChanges`。
    ///
    /// The menu oracle's click: suppress, click, receive an empty cursor, then `broadcastChanges`.
    pub(crate) fn replay_click(
        &mut self,
        slot: i32,
        button: i32,
        input: ContainerInput,
    ) -> StationSnapshot {
        self.suppress = true;
        self.do_click(slot, button, input);
        self.remote_carried.receive(HashedStack::Empty);
        self.suppress = false;
        self.broadcast();
        self.replay_view()
    }

    /// 切石机的按钮。返回假时官方不再广播。
    ///
    /// The stonecutter button. Vanilla does not broadcast when this returns false.
    pub(crate) fn replay_button(&mut self, button: i32) -> StationSnapshot {
        if self.click_button(button) {
            self.broadcast();
        }
        self.replay_view()
    }

    /// 重放铁砧改名。官方 `handleRenameItem` 调到 `setItemName`。
    pub(crate) fn replay_rename(&mut self, name: &str) -> StationSnapshot {
        self.set_item_name(name);
        self.replay_view()
    }

    pub(crate) fn set_replay_creative(&mut self, creative: bool) {
        self.creative = creative;
    }

    /// 重放的假世界：附魔台的种子、书架数，制图台的地图比例和锁定状态都固定下来。
    fn replay_seed(
        &mut self,
        seed: i32,
        fixed_world: bool,
        map_scale: i32,
        map_locked: bool,
        bookshelves: i32,
    ) {
        if self.kind == Kind::Enchantment {
            if let Some(slot) = self.data.get_mut(enchantment::SEED_SLOT) {
                *slot = seed;
            }
            self.replay_bookshelves = bookshelves;
        }
        if self.kind == Kind::Cartography {
            self.map_scale = map_scale;
            self.map_locked = map_locked;
        }
        self.replay_world =
            fixed_world && matches!(self.kind, Kind::Enchantment | Kind::Cartography);
    }

    /// 打开前换掉一格材料。同步压住，`slotsChanged` 会重算结果，state id 不动。
    ///
    /// Replace one ingredient before the menu opens. Updates stay suppressed, `slotsChanged`
    /// recomputes the result, and the state id does not move.
    pub(crate) fn replay_replace(&mut self, index: usize, stack: ItemStack) {
        let was = self.suppress;
        self.suppress = true;
        self.set_by_player(index, stack);
        self.suppress = was;
    }

    pub(crate) fn replay_view(&self) -> StationSnapshot {
        StationSnapshot {
            slots: self.slots.clone(),
            carried: self.carried.clone(),
            state_id: self.state_id,
            data: self.data.clone(),
        }
    }
}

/// 重放里菜单的一种。和 [`super::replay::ReplayShape`] 里工作台那几项对应。
///
/// One workstation menu in a replay. Matches the workstation variants of [`super::replay::ReplayShape`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorkKind {
    Inventory,
    Crafting,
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
    /// `NautilusInventoryMenu`：两格（鞍、身体），没有箱子格。
    ///
    /// `NautilusInventoryMenu`: saddle and body, with no chest slots.
    NautilusMount,
}

impl From<WorkKind> for Kind {
    fn from(kind: WorkKind) -> Self {
        match kind {
            WorkKind::Inventory => Self::Inventory,
            WorkKind::Crafting => Self::Crafting,
            WorkKind::Crafter => Self::Crafter,
            WorkKind::Stonecutter => Self::Stonecutter,
            WorkKind::Smithing => Self::Smithing,
            WorkKind::Furnace => Self::Furnace,
            WorkKind::BlastFurnace => Self::BlastFurnace,
            WorkKind::Smoker => Self::Smoker,
            WorkKind::Brewing => Self::Brewing,
            WorkKind::Loom => Self::Loom,
            WorkKind::Grindstone => Self::Grindstone,
            WorkKind::Anvil => Self::Anvil,
            WorkKind::Cartography => Self::Cartography,
            WorkKind::Enchantment => Self::Enchantment,
            WorkKind::NautilusMount => Self::Mount(0),
        }
    }
}

/// 重放看到的菜单。
///
/// What a replay observes.
pub(crate) struct StationSnapshot {
    pub slots: Vec<ItemStack>,
    pub carried: ItemStack,
    pub state_id: i32,
    pub data: Vec<i32>,
}

/// 造一个不连世界的菜单。`inventory` 是玩家那 46 格，合成格是空的。
/// `seeds` 按顺序用 `Slot.set` 放进菜单自己的格子，放的时候同步是压住的，
/// 只有合成结果那条官方本来就会推进的 state id 会动。
///
/// Builds a menu with no world. `inventory` is the player's 46 slots, with an empty crafting grid.
/// `seeds` are applied in order through `Slot.set` while updates are suppressed, so only the crafting
/// result's state id moves, which vanilla increments even before the synchronizer exists.
pub(crate) fn prepare_replay(
    kind: WorkKind,
    inventory: &[ItemStack],
    seeds: &[(usize, ItemStack)],
    data: &[i32],
    creative: bool,
    world: super::replay::ReplayWorld,
) -> Station {
    let mut station = Station::create(kind.into(), 1, BlockPos::new(0, 0, 0));
    station.creative = creative;
    station.replay_seed(
        world.seed,
        world.fixed,
        world.map_scale,
        world.map_locked,
        world.bookshelves,
    );
    station.replay_next_seeds = world.next_seeds;
    if station.replay_next_seeds.is_empty()
        && let Some(seed) = world.next_seed
    {
        station.replay_next_seeds.push(seed);
    }
    station.experience_level = world.experience_level;
    station.limited = world
        .limited_crafting
        .as_deref()
        .map(crate::recipe_book::RecipeSet::of_ids);
    let mut slots = vec![ItemStack::empty(); 46];
    for (index, stack) in inventory.iter().enumerate().take(slots.len()) {
        slots[index] = stack.clone();
    }
    station.load_player(&slots, 0);
    for (index, value) in data.iter().enumerate() {
        if let Some(slot) = station.data.get_mut(index) {
            *slot = *value;
        }
    }
    station.suppress = true;
    for &(index, ref stack) in seeds {
        if index < station.slots.len() {
            station.set_by_player(index, stack.clone());
        }
    }
    station.suppress = false;
    if station.kind == Kind::Crafter {
        station.refresh_crafter_result();
    }
    station
}

enum Cell {
    Menu(usize),
    Hidden(usize),
}

/// 坐骑物品栏的重放：鞍位能不能用、能穿什么都由 `mount` 按 Bamboo 自己的规则算，
/// 按给定列数建驮箱。
///
/// Build the equipment slots and chest of a mount; `mount` decides the saddle slot and
/// the allowed gear by Bamboo's own rules.
pub(crate) fn prepare_mount_replay(
    inventory: &[ItemStack],
    seeds: &[(usize, ItemStack)],
    creative: bool,
    mount: &mc_bamboo_blocks::entity::mob::Mob,
    columns: u8,
) -> Station {
    let mut station = Station::create(Kind::Mount(columns), 1, BlockPos::new(0, 0, 0));
    station.creative = creative;
    station.load_player(inventory, 0);
    station.mount = Some(mount::Mount {
        entity: 1,
        mob_type: mount.mob_type,
        saddle_usable: mc_bamboo_blocks::entity::mob::equine::inventory::saddle_usable(mount),
        chested: columns > 0,
        equips: Vec::new(),
    });
    station.suppress = true;
    for &(index, ref stack) in seeds {
        if index < station.slots.len() {
            station.set_by_player(index, stack.clone());
        }
    }
    station.suppress = false;
    station
}

fn in_range(dest: i64, start: usize, end: usize, backwards: bool) -> bool {
    if backwards {
        dest >= start as i64
    } else {
        dest < end as i64
    }
}

fn place_count(size: usize, kind: i32, stack: &ItemStack) -> i32 {
    match kind {
        0 => (stack.count as f32 / size as f32).floor() as i32,
        1 => 1,
        2 => stack.max_stack_size(),
        _ => stack.count,
    }
}

fn inventory_limit(stack: &ItemStack) -> i32 {
    CONTAINER_STACK_LIMIT.min(stack.max_stack_size())
}

fn copy_count(stack: &ItemStack, count: i32) -> ItemStack {
    if stack.is_empty() || count <= 0 {
        return ItemStack::empty();
    }
    let mut copy = stack.clone();
    copy.count = count;
    copy
}

fn split(stack: &mut ItemStack, amount: i32) -> ItemStack {
    if stack.is_empty() || amount <= 0 {
        return ItemStack::empty();
    }
    let taken_count = amount.min(stack.count);
    let taken = copy_count(stack, taken_count);
    stack.count -= taken_count;
    if stack.count <= 0 {
        *stack = ItemStack::empty();
    }
    taken
}

fn normalize(stack: ItemStack) -> ItemStack {
    if stack.is_empty() {
        ItemStack::empty()
    } else {
        stack
    }
}

fn stack_is_damaged(stack: &ItemStack) -> bool {
    if stack.is_empty() {
        return false;
    }
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::components::{ComponentValue, defaults};
    let patch = stack.patch();
    let resolve = |kind| defaults::resolve(stack.item, &patch, kind);
    let int = |kind| match resolve(kind) {
        Some(ComponentValue::MaxDamage(value) | ComponentValue::Damage(value)) => Some(*value),
        _ => None,
    };
    let (Some(max_damage), Some(damage)) = (int(kinds::MAX_DAMAGE), int(kinds::DAMAGE)) else {
        return false;
    };
    if resolve(kinds::UNBREAKABLE).is_some() {
        return false;
    }
    damage.clamp(0, max_damage) > 0
}

fn spectator(region: &Region, id: PlayerId) -> bool {
    region
        .players
        .get(&id)
        .is_some_and(|player| player.game_mode == GameMode::Spectator)
}

fn send_outgoing(region: &mut Region, id: PlayerId, container_id: i32, packets: Vec<Outgoing>) {
    for packet in packets {
        match packet {
            Outgoing::Content {
                state_id,
                items,
                carried,
            } => region.links.send(
                id,
                &ContainerSetContent {
                    container_id,
                    state_id,
                    items: &items,
                    carried: &carried,
                },
            ),
            Outgoing::Slot {
                state_id,
                slot,
                stack,
            } => region.links.send(
                id,
                &ContainerSetSlot {
                    container_id,
                    state_id,
                    slot,
                    stack: &stack,
                },
            ),
            Outgoing::Data { id: data_id, value } => region.links.send(
                id,
                &ContainerSetData {
                    container_id,
                    id: data_id,
                    value,
                },
            ),
            Outgoing::Carried(stack) => {
                region.links.send(id, &SetCursorItem { stack: &stack });
            }
        }
    }
}

/// 官方 `BlockEntity.setChanged` 里通知比较器的那一步。方块是空气时不通知。
///
/// The comparator half of vanilla `BlockEntity.setChanged`. Air does not notify.
fn notify_machine(world: &mut World, pos: BlockPos) {
    let state = world.block_state(pos);
    if state.is_air() {
        return;
    }
    world.update_neighbour_for_output_signal(pos, state.block());
}

/// 这个菜单是不是合成器。`container_slot_state_changed` 只认它。
///
/// Whether this menu is a crafter. `container_slot_state_changed` only concerns it.
pub(crate) fn is_crafter_menu(station: &Station) -> bool {
    station.kind == Kind::Crafter
}

/// 从世界读回合成器的九格、禁用位和 `triggered`，再刷新结果格。
///
/// Read a crafter's nine slots, disabled bits and `triggered` from the world, then refresh
/// the result preview.
fn pull_crafter(region: &mut Region, station: &mut Station) {
    let pos = station.pos;
    let disabled = region.redstone.crafter_disabled(pos);
    let triggered = region
        .chunks
        .block(pos)
        .is_some_and(|state| BlockState(state).get(TRIGGERED));
    let slots = container::entry_at(region, pos, ContainerKind::Crafter)
        .slots
        .clone();
    for index in 0..9 {
        station.slots[index] = slots.get(index).cloned().unwrap_or_else(ItemStack::empty);
        station.data[index] = i32::from(disabled & (1 << index) != 0);
    }
    station.crafter_maps = Some(std::sync::Arc::clone(&region.global.maps));
    station.data[9] = i32::from(triggered);
    station.refresh_crafter_result();
}

/// 把九格写回世界。内容变了才通知旁边的比较器，官方 `CrafterBlockEntity.setItem`。
///
/// Write the nine slots back. Only changed contents notify neighbouring comparators, like
/// `CrafterBlockEntity.setItem`.
fn flush_crafter(region: &mut Region, station: &mut Station) {
    let wanted = station.slots[..9].to_vec();
    let changed = {
        let entry = container::entry_at(region, station.pos, ContainerKind::Crafter);
        if entry.slots.len() != wanted.len() || entry.slots == wanted {
            false
        } else {
            entry.slots.clone_from_slice(&wanted);
            true
        }
    };
    if !changed {
        return;
    }
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    set_changed(&mut world, station.pos);
}

fn pull_machine(region: &mut Region, station: &mut Station) {
    match station.kind {
        Kind::Mount(_) => mount::pull(region, station),
        Kind::Crafter => pull_crafter(region, station),
        Kind::Furnace | Kind::BlastFurnace | Kind::Smoker => {
            let (level, _) = region.block_level();
            let Some(entity) = level.block_entities.get::<FurnaceEntity>(station.pos) else {
                return;
            };
            for (index, stack) in entity.items().iter().enumerate() {
                station.slots[index] = stack.clone();
            }
            station.data = entity.data_values().to_vec();
        }
        Kind::Brewing => {
            let (level, _) = region.block_level();
            let Some(entity) = level.block_entities.get::<BrewingStandEntity>(station.pos) else {
                return;
            };
            for (index, stack) in entity.items().iter().enumerate() {
                station.slots[index] = stack.clone();
            }
            station.data = entity.data_values().to_vec();
        }
        Kind::Beacon => {
            let (level, _) = region.block_level();
            let Some(entity) = level.block_entities.get::<BeaconBlockEntity>(station.pos) else {
                return;
            };
            station.data = entity.data_values().to_vec();
        }
        _ => {}
    }
}

fn flush_machine(region: &mut Region, id: PlayerId, station: &mut Station) {
    if let Kind::Mount(_) = station.kind {
        mount::flush(region, station);
        return;
    }
    if station.kind == Kind::Crafter {
        flush_crafter(region, station);
        return;
    }
    let set = station.machine_set;
    let content = station.machine_content;
    let awards = station.furnace_awards;
    let brewed = std::mem::take(&mut station.brewed_potions);
    station.machine_set = [false; 5];
    station.machine_content = [false; 5];
    station.furnace_awards = 0;
    // `PotionSlot.onTake` 的 `BREWED_POTION`，取几次报几次。
    // `BREWED_POTION` from `PotionSlot.onTake`, once per take.
    for _ in 0..brewed {
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:brewed_potion",
            serde_json::json!({}),
        );
    }
    let dirty = set.iter().any(|flag| *flag) || content.iter().any(|flag| *flag) || awards > 0;
    if !dirty {
        return;
    }
    let pos = station.pos;
    match station.kind {
        Kind::Furnace | Kind::BlastFurnace | Kind::Smoker => {
            let stacks = station.slots[..3].to_vec();
            let touched =
                set[..3].iter().any(|flag| *flag) || content[..3].iter().any(|flag| *flag);
            // 官方 `awardUsedRecipesAndPopExperience(player)` 用玩家脚底的位置生成球。
            // Official `awardUsedRecipesAndPopExperience(player)` spawns orbs at the
            // player's feet position.
            let position = region
                .players
                .get(&id)
                .map(|player| player.position())
                .unwrap_or_else(|| {
                    Vec3::new(
                        f64::from(pos.x) + 0.5,
                        f64::from(pos.y) + 0.5,
                        f64::from(pos.z) + 0.5,
                    )
                });
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            let awarded = world
                .with_block_entity::<FurnaceEntity, _>(pos, |entity, world| {
                    for slot in 0..3 {
                        if set[slot] {
                            entity.set_item(slot, stacks[slot].clone());
                        } else if content[slot] {
                            entity.write_item(slot, stacks[slot].clone());
                        }
                    }
                    (0..awards)
                        .map(|_| {
                            let recipes = entity.award_experience(world, position, Some(id.0));
                            (recipes, entity.items().clone())
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            // 菜单格子的 `setChanged`。原料格的 `setItem` 自己也会通知，这里内容已经是最终的，合并成一次。
            //
            // A menu slot's `setChanged`. The input `setItem` notifies too; the slots are already
            // final, so this is the one comparator update.
            if touched {
                notify_machine(&mut world, pos);
            }
            drop(world);
            drop(level);
            for (recipes, items) in awarded {
                award_furnace_recipes(region, id, &recipes, &items);
            }
        }
        Kind::Brewing => {
            let stacks = station.slots[..5].to_vec();
            let touched = set.iter().any(|flag| *flag) || content.iter().any(|flag| *flag);
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            let _ = world.with_block_entity::<BrewingStandEntity, _>(pos, |entity, _world| {
                for slot in 0..5 {
                    if set[slot] || content[slot] {
                        entity.set_item(slot, stacks[slot].clone());
                    }
                }
            });
            // 酿造台 `setItem` 和菜单格子都会 `setChanged`。写完再通知一次。
            //
            // Brewing `setItem` and the menu slot both call `setChanged`. Notify once after the write.
            if touched {
                notify_machine(&mut world, pos);
            }
        }
        _ => {}
    }
}

/// `stack.get(DataComponents.POTION_CONTENTS) != null`：药水、喷溅和滞留药水默认就带。
///
/// `stack.get(DataComponents.POTION_CONTENTS) != null`; potions, splash and lingering
/// potions carry it by default.
fn has_potion_contents(stack: &ItemStack) -> bool {
    !stack.is_empty()
        && mc_bamboo_protocol::components::defaults::resolve(
            stack.item,
            &stack.patch(),
            mc_bamboo_data::registries::data_component_type::POTION_CONTENTS,
        )
        .is_some()
}

/// `awardUsedRecipesAndPopExperience` 在出完经验球之后的两步：`awardRecipes` 解锁这些配方，
/// 再逐条 `triggerRecipeCrafted(recipe, items)`，`items` 是熔炉这时的三格。
///
/// The two steps of `awardUsedRecipesAndPopExperience` after the orbs: `awardRecipes`
/// unlocks the recipes, then `triggerRecipeCrafted(recipe, items)` runs for each, with the
/// furnace's three slots as `items`.
fn award_furnace_recipes(
    region: &mut Region,
    id: PlayerId,
    recipes: &[std::borrow::Cow<'static, str>],
    items: &[ItemStack],
) {
    let source = region.global.data.recipe_source();
    let found = recipes
        .iter()
        .filter_map(|recipe| source.manager().recipe(recipe));
    crate::recipe_book::add_recipes(region, id, found);
    for recipe in recipes {
        crafted::trigger_recipe_crafted(region, id, recipe, items);
    }
}

/// `EnchantmentMenu.clickMenuButton` 附魔成功后的 `player.awardStat(Stats.ENCHANT_ITEM)`，
/// 每次附魔记一次。
///
/// The `player.awardStat(Stats.ENCHANT_ITEM)` after a successful enchant in
/// `EnchantmentMenu.clickMenuButton`, once per enchant.
fn award_enchant_item(region: &mut Region, id: PlayerId, station: &Station) {
    let enchants = station
        .effects
        .iter()
        .filter(|effect| matches!(effect, WorldEffect::Enchant))
        .count();
    for _ in 0..enchants {
        crate::item_use_stats::award_custom(
            region,
            id,
            mc_bamboo_data::registries::custom_stat::ENCHANT_ITEM,
            1,
        );
    }
}

/// 附魔成功后的 `ENCHANTED_ITEM.trigger(player, 附好的物品, 花掉的等级)`。只有附魔台触发，
/// `/enchant` 和附魔书上铁砧都不触发。
///
/// `ENCHANTED_ITEM.trigger(player, the enchanted item, levels spent)` after a successful
/// enchant. Only the enchanting table fires it; `/enchant` and an anvil do not.
fn record_enchanted_item(region: &mut Region, id: PlayerId, item: i32, levels: i32) {
    let item = mc_bamboo_data::items::ITEMS
        .get(item as usize)
        .map_or("minecraft:air", |item| item.name);
    crate::advancement_triggers::record(
        region,
        id,
        "minecraft:enchanted_item",
        serde_json::json!({"item": item, "level": levels}),
    );
}

/// 取出铁砧、制图台、附魔台、锻造台、切石机、织布机结果时的世界效果，顺序和官方 `onTake`
/// 一致。
fn roll_world_effects(region: &mut Region, id: PlayerId, station: &mut Station) {
    if station.effects.is_empty() {
        return;
    }
    award_enchant_item(region, id, station);
    let pos = station.pos;
    let game_time = region.tick.game_time();
    // `AnvilMenu.onTake`：创造模式（`hasInfiniteMaterials`）或方块已经不是铁砧时不取数也不损坏；
    // 否则从玩家随机源取一次 `nextFloat`，小于 0.12 才损坏。
    // `AnvilMenu.onTake`: creative (`hasInfiniteMaterials`) or a block that is no longer an
    // anvil draws nothing and does no damage; otherwise one `nextFloat` from the player's
    // random, below 0.12 damaging it.
    let draw = station.effects.contains(&WorldEffect::Anvil)
        && region.chunks.block(pos).is_some_and(|state| {
            BlockState(state).is_tagged(mc_bamboo_data::tags::block_tags::ANVIL)
        })
        && region
            .players
            .get_mut(&id)
            .filter(|player| player.game_mode != GameMode::Creative)
            .is_some_and(|player| player.random.next_float() < 0.12);
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        for effect in std::mem::take(&mut station.effects) {
            match effect {
                WorldEffect::Anvil => {
                    let state = world.block_state(pos);
                    let damaged =
                        if draw && state.is_tagged(mc_bamboo_data::tags::block_tags::ANVIL) {
                            damage_anvil(state)
                        } else {
                            None
                        };
                    if draw && state.is_tagged(mc_bamboo_data::tags::block_tags::ANVIL) {
                        match damaged {
                            None => {
                                world.remove_block(pos);
                                world.level_event(1029, pos, 0);
                            }
                            Some(next) => {
                                world.set_block(pos, next, 2);
                                world.level_event(1030, pos, 0);
                            }
                        }
                    } else {
                        world.level_event(1030, pos, 0);
                    }
                }
                WorldEffect::Cartography | WorldEffect::Stonecutter | WorldEffect::Loom => {
                    if station.last_take_sound_time != Some(game_time) {
                        station.last_take_sound_time = Some(game_time);
                        let sound = match effect {
                            WorldEffect::Cartography => {
                                "minecraft:ui.cartography_table.take_result"
                            }
                            WorldEffect::Stonecutter => "minecraft:ui.stonecutter.take_result",
                            _ => "minecraft:ui.loom.take_result",
                        };
                        world.play_sound(
                            Vec3::new(
                                f64::from(pos.x) + 0.5,
                                f64::from(pos.y) + 0.5,
                                f64::from(pos.z) + 0.5,
                            ),
                            sounds::sound_event(sound),
                            sounds::BLOCKS,
                            1.0,
                            1.0,
                            false,
                        );
                    }
                }
                WorldEffect::Smithing => world.level_event(1044, pos, 0),
                WorldEffect::Enchant => {
                    let pitch = 0.9 + world.random().next_float() * 0.1;
                    world.play_sound(
                        Vec3::new(
                            f64::from(pos.x) + 0.5,
                            f64::from(pos.y) + 0.5,
                            f64::from(pos.z) + 0.5,
                        ),
                        sounds::sound_event("minecraft:block.enchantment_table.use"),
                        sounds::BLOCKS,
                        1.0,
                        pitch,
                        false,
                    );
                }
            }
        }
        world.drain_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
}

/// `AnvilBlock.damage`：保留朝向，最后一档返回 `None`。
fn damage_anvil(state: BlockState) -> Option<BlockState> {
    let facing = state.try_get(mc_bamboo_blocks::state::HORIZONTAL_FACING);
    let next = if state.is(blocks::ANVIL) {
        Some(BlockState(blocks::CHIPPED_ANVIL))
    } else if state.is(blocks::CHIPPED_ANVIL) {
        Some(BlockState(blocks::DAMAGED_ANVIL))
    } else {
        None
    }?;
    Some(match facing {
        Some(facing) => next.with(mc_bamboo_blocks::state::HORIZONTAL_FACING, facing),
        None => next,
    })
}

fn roll_grindstone(region: &mut Region, station: &mut Station) {
    if station.awards.is_empty() {
        return;
    }
    let pos = station.pos;
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        let center = Vec3::new(
            f64::from(pos.x) + 0.5,
            f64::from(pos.y) + 0.5,
            f64::from(pos.z) + 0.5,
        );
        for amount in std::mem::take(&mut station.awards) {
            // 官方先 `getExperienceAmount`（一次 `nextInt`），再在方块中心调
            // `ExperienceOrb.award`，最后发 `levelEvent(1042)`。
            // Official draws `getExperienceAmount`'s `nextInt` first, then calls
            // `ExperienceOrb.award` at the block centre, then sends `levelEvent(1042)`.
            let reward = grindstone::experience_amount(world.random(), amount);
            mc_bamboo_blocks::entity::award(&mut world, center, reward);
            world.level_event(1042, pos, 0);
        }
        world.drain_effects()
    };
    crate::interaction::send_effects(region, None, &effects);
}

#[cold]
#[inline(never)]
fn checked_station_click(
    region: &mut Region,
    id: PlayerId,
    station: &mut Station,
    packet: &ClickPacket,
) -> bool {
    let watches_drops = region.hook_mask & (1 << mc_bamboo_plugin::abi::ITEM_DROP) != 0;
    let watches_results = region.hook_mask & (1 << mc_bamboo_plugin::abi::CRAFT_RESULT) != 0;
    if !watches_results && !watches_drops && station.kind != Kind::Anvil {
        station.click(
            i32::from(packet.slot),
            i32::from(packet.button),
            packet.input,
        );
        return false;
    }
    // 槽位、菜单随机源和地图改动一起提交。 / Commit slots, menu randomness and map changes together.
    let Some(player) = region.players.get(&id) else {
        return true;
    };
    let proposed = if watches_results {
        let now = region.global.time.0;
        let Some(proposed) = station.click_asking(&region.plugins, now, player, packet) else {
            return true;
        };
        proposed
    } else {
        let mut proposed = station.clone();
        proposed.click(
            i32::from(packet.slot),
            i32::from(packet.button),
            packet.input,
        );
        proposed
    };
    if watches_drops
        && proposed.thrown.iter().any(|s| {
            crate::plugin::drop_stack(
                &mut region.plugins,
                region.global.time.0,
                player,
                s.item,
                s.count,
            )
        })
    {
        return true;
    }
    if proposed.anvil_cost > 0
        && region.hook_mask & (1 << mc_bamboo_plugin::abi::EXPERIENCE_CHANGE) != 0
    {
        let mut next = player.experience;
        next.give_levels(-proposed.anvil_cost);
        if crate::plugin::experience_change(&mut region.plugins, region.global.time.0, player, next)
        {
            return true;
        }
    }
    *station = proposed;
    false
}

fn apply_click(
    region: &mut Region,
    maps: Option<&mut crate::map::MapStore>,
    id: PlayerId,
    station: &mut Station,
    packet: &ClickPacket,
) -> Option<super::Changes> {
    let (creative, experience_level, selected, inv) = {
        let player = region.players.get(&id)?;
        (
            player.game_mode == GameMode::Creative,
            player.experience.level,
            player.inventory.selected,
            player.inventory.slots.clone(),
        )
    };
    station.creative = creative;
    station.experience_level = experience_level;
    station.load_player(&inv, selected);
    pull_machine(region, station);
    let stored = watched_storage(region, station);
    station.set_limited(limited_for(region, id).as_ref());
    let mut maps = maps;
    if matches!(station.kind, Kind::Cartography | Kind::Crafting) && station.in_world {
        let store = match maps.as_deref_mut() {
            Some(store) => store,
            None => std::sync::Arc::make_mut(&mut region.global.maps),
        };
        station.world_maps = Some(std::mem::take(store));
    }
    let before = station.state_id;
    let checked = region.hook_mask
        & ((1 << mc_bamboo_plugin::abi::CRAFT_RESULT)
            | (1 << mc_bamboo_plugin::abi::ITEM_DROP)
            | (1 << mc_bamboo_plugin::abi::EXPERIENCE_CHANGE))
        != 0;
    let refused = if checked {
        checked_station_click(region, id, station, packet)
    } else {
        station.click(
            i32::from(packet.slot),
            i32::from(packet.button),
            packet.input,
        );
        false
    };
    if let Some(taken) = station.world_maps.take() {
        let store = match maps {
            Some(store) => store,
            None => std::sync::Arc::make_mut(&mut region.global.maps),
        };
        *store = taken;
    }
    if refused {
        station.send_all();
        return None;
    }
    if !station.enchantment_changes.is_empty() {
        station.suppress = true;
        for stack in std::mem::take(&mut station.enchantment_changes) {
            station.refresh_enchantment(&stack, Some(&region.chunks));
        }
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::PREPARE_ENCHANT) != 0
            && station.data[..enchantment::OPTIONS]
                .iter()
                .any(|&cost| cost > 0)
            && crate::plugin::prepare_enchant(
                region,
                id,
                station.pos,
                station.slots[0].item,
                &station.data,
            )
        {
            enchantment::clear_offers(&mut station.data);
        }
        station.suppress = false;
    }
    for (slot, hash) in &packet.changed_slots {
        station.receive(*slot, hash.clone());
    }
    station.remote_carried.receive(packet.carried.clone());
    if matches!(station.preview, Preview::Pending(_))
        && let Some(player) = region.players.get(&id)
    {
        station.finish_preview(&region.plugins, region.global.time.0, player);
    }
    // 官方在点击当中就 `player.drop`，排在取结果的世界效果之前。
    // Vanilla calls `player.drop` during the click, before the take-result world effects.
    for stack in std::mem::take(&mut station.thrown) {
        crate::drops::spawn_throw(region, id, stack);
    }
    let sounds = std::mem::take(&mut station.bundle_sounds);
    super::bundle::send_sounds(region, id, &sounds);
    let anvil_cost = std::mem::take(&mut station.anvil_cost);
    if anvil_cost > 0
        && let Some(player) = region.players.get_mut(&id)
    {
        player.give_experience_levels(-anvil_cost);
    }
    crafted::award(region, id, station);
    let used = std::mem::take(&mut station.used_recipes);
    crafted::award_used_recipes(region, id, used);
    roll_grindstone(region, station);
    roll_world_effects(region, id, station);
    if let Some(player) = region.players.get_mut(&id) {
        station.write_player(&mut player.inventory);
    }
    flush_machine(region, id, station);
    pull_machine(region, station);
    if packet.state_id != before {
        station.send_all();
    } else {
        station.broadcast();
    }
    stored.map(|stored| storage_changes(station, &stored))
}

/// 有人听 `ContainerChange` 时记下储物格原来的样子。
/// The storage as it was, when somebody listens to `ContainerChange`.
pub(super) fn watched_storage(region: &Region, station: &Station) -> Option<Vec<ItemStack>> {
    (region
        .extended_hooks
        .contains(mc_bamboo_plugin::abi::CONTAINER_CHANGE)
        && !station.storage().is_empty())
    .then(|| station.storage().to_vec())
}

fn storage_changes(station: &Station, before: &[ItemStack]) -> super::Changes {
    use crate::plugin::Place;
    let place = station
        .mounted()
        .map_or(Place::Block(station.pos), Place::Entity);
    super::Changes::new(station.container_id, place, before, station.storage())
}

/// 右键工作台、合成器、切石机、锻造台、熔炉、酿造台、织布机或砂轮。不是这些方块就返回 `false`。
///
/// Right-click a crafting table, crafter, stonecutter, smithing table, furnace, brewing stand,
/// loom, or grindstone. Returns `false` for every other block.
pub(crate) fn try_open(region: &mut Region, id: PlayerId, pos: BlockPos) -> bool {
    let Some(state) = region.chunks.block(pos) else {
        return false;
    };
    let Some(kind) = Kind::from_block(state) else {
        return false;
    };
    if !region.players.contains_key(&id) {
        return false;
    }
    if kind.lockable() && super::locked_message(region, id, &Target::Single(pos), kind.title()) {
        return false;
    }
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::CONTAINER_OPEN) != 0
        && super::ask_open(
            region,
            id,
            kind.menu_type(),
            crate::plugin::Place::Block(pos),
        )
    {
        return false;
    }
    crate::lectern::close_for_other_menu(region, id);
    if region.menus.contains_key(&id) {
        super::close_menu(region, id);
    }
    let Some((container_id, creative, experience_level, selected, inv)) =
        region.players.get_mut(&id).map(|player| {
            player.container_counter = player.container_counter % 100 + 1;
            (
                player.container_counter,
                player.game_mode == GameMode::Creative,
                player.experience.level,
                player.inventory.selected,
                player.inventory.slots.clone(),
            )
        })
    else {
        return false;
    };
    let mut station = Station::create(kind, container_id, pos);
    station.preview = Preview::for_region(region.hook_mask);
    station.open_recipes(region.global.data.recipe_source());
    station.creative = creative;
    station.experience_level = experience_level;
    station.in_world = true;
    station.load_player(&inv, selected);
    if kind == Kind::Enchantment {
        let seed = region
            .players
            .get(&id)
            .map(|player| player.enchantment_seed)
            .unwrap_or(0);
        if let Some(slot) = station.data.get_mut(enchantment::SEED_SLOT) {
            *slot = seed;
        }
    }
    pull_machine(region, &mut station);
    station.send_all();
    let title = if kind.nameable() {
        super::menu_title(region, &Target::Single(pos), kind.title())
    } else {
        Component::translate(kind.title(), [])
    };
    region.links.send(
        id,
        &OpenScreen {
            container_id,
            menu_type: kind.menu_type(),
            title: &title,
        },
    );
    let packets = std::mem::take(&mut station.packets);
    send_outgoing(region, id, container_id, packets);
    let mut menu = Menu::new(container_id, ContainerKind::Chest, Target::Single(pos), 0);
    menu.station = Some(station);
    region.menus.insert(id, menu);
    true
}

#[cfg(test)]
pub(crate) fn click_menu(region: &mut Region, id: PlayerId, packet: ClickPacket) {
    click_menu_with_maps(region, None, id, packet);
}

pub(crate) fn click_menu_with_maps(
    region: &mut Region,
    maps: Option<&mut crate::map::MapStore>,
    id: PlayerId,
    packet: ClickPacket,
) {
    let matches = region
        .menus
        .get(&id)
        .is_some_and(|menu| menu.station.is_some() && menu.container_id == packet.container_id);
    if !matches {
        return;
    }
    let valid = region.menus.get(&id).is_some_and(|menu| {
        menu.station
            .as_ref()
            .is_some_and(|station| station.still_valid(region, id))
    });
    if !valid {
        debug!(
            player = id.0,
            "ignoring a click on a menu that is no longer valid"
        );
        return;
    }
    let Some(mut menu) = region.menus.remove(&id) else {
        return;
    };
    let mut changes = None;
    if let Some(station) = menu.station.as_mut() {
        if !station.valid_slot(packet.slot) {
            debug!(
                player = id.0,
                slot = packet.slot,
                "ignoring a click on an unknown slot"
            );
        } else if spectator(region, id) {
            resend(region, id, station);
        } else {
            changes = apply_click(region, maps, id, station, &packet);
            let packets = std::mem::take(&mut station.packets);
            let container_id = station.container_id;
            send_outgoing(region, id, container_id, packets);
        }
    }
    region.menus.insert(id, menu);
    if let Some(changes) = changes {
        changes.report(region, id);
    }
}

/// 命令写入 2×2 合成格时，和点菜单一样立即重算并同步结果。
/// Recompute and send the personal crafting result when a command writes an input slot.
pub(crate) fn set_crafting_input(
    region: &mut Region,
    id: PlayerId,
    slot: usize,
    stack: ItemStack,
) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    player.inventory.slots[slot] = stack;
    refresh_inventory_craft(region, id);
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    mark_inventory_slot(player, slot);
    if !region.menus.contains_key(&id) {
        crate::inventory::send_slot(player, &mut region.links, slot);
    }
    true
}

/// 官方 `InventoryMenu.slotsChanged`：按 2×2 合成格当前的内容重算结果格，马上发给玩家
/// （`slotChangedCraftingGrid` 直接发包，不等 `broadcastChanges`）。
///
/// Official `InventoryMenu.slotsChanged`: recompute the result slot from the current 2×2
/// grid and send it to the player at once (`slotChangedCraftingGrid` sends the packet itself
/// instead of waiting for `broadcastChanges`).
pub(crate) fn refresh_inventory_craft(region: &mut Region, id: PlayerId) {
    let limited = limited_for(region, id);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let mut station = Station::from_player(player, region.hook_mask);
    station.set_limited(limited.as_ref());
    station.refresh_craft();
    if matches!(station.preview, Preview::Pending(_)) {
        station.finish_preview(&region.plugins, region.global.time.0, player);
    }
    player.inventory_cursor.recipe_used = station.recipe_used.take();
    player.inventory_cursor.answer = station.answer.take();
    player.inventory.slots[0] = std::mem::take(&mut station.slots[0]);
    crate::inventory::send_slot(player, &mut region.links, 0);
}

pub(super) fn refuse_drag(region: &mut Region, id: PlayerId, container: i32) -> bool {
    let Some(p) = region.players.get(&id) else {
        return false;
    };
    let (status, mode, carried, slots) = match region.menus.get(&id) {
        Some(menu) if menu.container_id == container => match &menu.station {
            Some(s) => (
                s.quickcraft_status,
                s.quickcraft_type,
                &s.carried,
                &s.quickcraft_slots,
            ),
            None => (
                menu.quickcraft_status,
                menu.quickcraft_type,
                &menu.carried,
                &menu.quickcraft_slots,
            ),
        },
        None if container == 0 => {
            let c = &p.inventory_cursor;
            (
                c.quickcraft_status,
                c.quickcraft_type,
                &c.carried,
                &c.quickcraft_slots,
            )
        }
        _ => return false,
    };
    if status != 1 || carried.is_empty() || slots.is_empty() {
        return false;
    }
    let slots: Vec<_> = slots
        .iter()
        .flat_map(|slot| (*slot as u16).to_le_bytes())
        .collect();
    crate::plugin::inventory_drag(
        &mut region.plugins,
        region.global.time.0,
        p,
        container,
        mode,
        carried,
        &slots,
    )
}

pub(super) fn reset_drag(region: &mut Region, id: PlayerId) {
    if let Some(menu) = region.menus.get_mut(&id) {
        if let Some(station) = &mut menu.station {
            station.reset_quick_craft()
        } else {
            menu.quickcraft_status = 0;
            menu.quickcraft_slots.clear();
        }
    } else if let Some(p) = region.players.get_mut(&id) {
        p.inventory_cursor.quickcraft_status = 0;
        p.inventory_cursor.quickcraft_slots.clear();
    }
}

pub(super) fn resend(region: &mut Region, id: PlayerId, station: &mut Station) {
    station.send_all();
    let packets = std::mem::take(&mut station.packets);
    send_outgoing(region, id, station.container_id, packets);
}

pub(super) fn resend_inventory(region: &mut Region, id: PlayerId) {
    let packets = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        let mut station = Station::from_player(player, region.hook_mask);
        station.send_all();
        player.inventory.set_state_id(station.state_id);
        station.store_cursor(&mut player.inventory_cursor);
        std::mem::take(&mut station.packets)
    };
    send_outgoing(region, id, 0, packets);
}

pub(crate) fn click_inventory(region: &mut Region, id: PlayerId, packet: ClickPacket) {
    if spectator(region, id) {
        resend_inventory(region, id);
        return;
    }
    let limited = limited_for(region, id);
    let (packets, sounds, thrown, used) = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        let mut station = Station::from_player(player, region.hook_mask);
        station.set_limited(limited.as_ref());
        if !station.valid_slot(packet.slot) {
            debug!(
                player = id.0,
                slot = packet.slot,
                "ignoring a click on an unknown slot"
            );
            return;
        }
        let before = station.state_id;
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::CRAFT_RESULT) != 0 {
            let now = region.global.time.0;
            let Some(proposed) = station.click_asking(&region.plugins, now, player, &packet) else {
                resend_inventory(region, id);
                return;
            };
            station = proposed;
        } else {
            station.click(
                i32::from(packet.slot),
                i32::from(packet.button),
                packet.input,
            );
        }
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::ITEM_DROP) != 0
            && station.thrown.iter().any(|s| {
                crate::plugin::drop_stack(
                    &mut region.plugins,
                    region.global.time.0,
                    player,
                    s.item,
                    s.count,
                )
            })
        {
            resend_inventory(region, id);
            return;
        }
        for (slot, hash) in &packet.changed_slots {
            station.receive(*slot, hash.clone());
        }
        station.remote_carried.receive(packet.carried.clone());
        if matches!(station.preview, Preview::Pending(_)) {
            station.finish_preview(&region.plugins, region.global.time.0, player);
        }
        if packet.state_id != before {
            station.send_all();
        } else {
            station.broadcast();
        }
        station.write_player(&mut player.inventory);
        player.inventory.set_state_id(station.state_id);
        station.store_cursor(&mut player.inventory_cursor);
        crafted::award_to(player, &mut station);
        (
            std::mem::take(&mut station.packets),
            std::mem::take(&mut station.bundle_sounds),
            std::mem::take(&mut station.thrown),
            std::mem::take(&mut station.used_recipes),
        )
    };
    crafted::award_used_recipes(region, id, used);
    // 官方 `player.drop`：点窗口外、Q、放不回物品栏的东西都生成物品实体。
    // Vanilla `player.drop`: a click outside the window, Q, and whatever does not fit
    // back into the inventory all become item entities.
    for stack in thrown {
        crate::drops::spawn_throw(region, id, stack);
    }
    send_outgoing(region, id, 0, packets);
    super::bundle::send_sounds(region, id, &sounds);
    // 玩家物品栏菜单的音效在写完玩家状态、发完包之后再发给所有人。
    // The inventory menu's sounds go out after the player state and packets.
}

/// `ServerboundContainerSlotStateChangedPacket`：切换合成器菜单里一格的禁用状态。
///
/// 官方只看非旁观者、`containerId` 对得上、菜单是 `CrafterMenu`、容器是 `CrafterBlockEntity`，
/// 然后 `CrafterBlockEntity.setSlotState(slotId, newState)`：下标越界或者这一格有东西就不改。
/// `newState` 为真表示启用（禁用位清零）。数据槽在下一次 `broadcastChanges` 发给客户端。
///
/// `ServerboundContainerSlotStateChangedPacket`: toggle a crafter slot. Vanilla checks for a
/// non-spectator, a matching `containerId`, a `CrafterMenu` and a `CrafterBlockEntity`, then calls
/// `setSlotState`: out-of-range indices and filled slots are ignored. `newState` true enables.
/// The data slot goes to the client on the next `broadcastChanges`.
pub(crate) fn on_slot_state_changed(
    region: &mut Region,
    id: PlayerId,
    container_id: i32,
    slot_id: i32,
    new_state: bool,
) {
    if spectator(region, id) {
        return;
    }
    let matches = region.menus.get(&id).is_some_and(|menu| {
        menu.container_id == container_id && menu.station.as_ref().is_some_and(is_crafter_menu)
    });
    if !matches {
        return;
    }
    let Some(pos) = region
        .menus
        .get(&id)
        .and_then(|menu| menu.target.positions().into_iter().next())
    else {
        return;
    };
    if container::kind_at(region, pos) != Some(ContainerKind::Crafter) {
        return;
    }
    let Ok(slot) = usize::try_from(slot_id) else {
        return;
    };
    if slot >= 9
        || !container::entry_at(region, pos, ContainerKind::Crafter)
            .slots
            .get(slot)
            .is_some_and(ItemStack::is_empty)
    {
        return;
    }
    let mask = region.redstone.crafter_disabled(pos);
    let bit = 1u16 << slot;
    let updated = if new_state { mask & !bit } else { mask | bit };
    // 官方 `setSlotState` 即使值没变也照样 `setChanged()`，这里不做提前返回。
    //
    // `setSlotState` calls `setChanged()` even when the value did not change, so no early return here.
    region.redstone.set_crafter_disabled(pos, updated);
    if let Some(menu) = region.menus.get_mut(&id)
        && let Some(station) = menu.station.as_mut()
        && let Some(data) = station.data.get_mut(slot)
    {
        *data = i32::from(!new_state);
    }
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    set_changed(&mut world, pos);
}

pub(crate) fn on_button(region: &mut Region, id: PlayerId, container_id: i32, button: i32) {
    if spectator(region, id) {
        return;
    }
    let matches = region.menus.get(&id).is_some_and(|menu| {
        menu.station.is_some()
            && menu.container_id == container_id
            && menu
                .station
                .as_ref()
                .is_some_and(|station| station.still_valid(region, id))
    });
    if !matches {
        return;
    }
    let Some(mut menu) = region.menus.remove(&id) else {
        return;
    };
    if let Some(station) = menu.station.as_mut() {
        if station.kind == Kind::Enchantment {
            if let Some(player) = region.players.get(&id) {
                station.creative = player.game_mode == GameMode::Creative;
                station.experience_level = player.experience.level;
            }
            // 官方只在 `getEnchantmentList` 非空时才 `onEnchantmentPerformed`：
            // 扣等级、从玩家随机源换新种子，再把 DataSlot 设成新种子。
            // Official calls `onEnchantmentPerformed` only when the list is
            // non-empty: deduct levels, draw a new seed, then set the DataSlot.
            if station.can_click_enchantment(button) {
                let list = station.enchantment_selection(button);
                if !list.is_empty() {
                    if region.hook_mask & (1 << mc_bamboo_plugin::abi::ENCHANT_ITEM) != 0
                        && crate::plugin::enchant_item(
                            region,
                            id,
                            station.pos,
                            station.slots[0].item,
                            button,
                            station.data[button as usize],
                            list.len(),
                        )
                    {
                        resend(region, id, station);
                        region.menus.insert(id, menu);
                        return;
                    }
                    if region.hook_mask & (1 << mc_bamboo_plugin::abi::EXPERIENCE_CHANGE) != 0
                        && let Some(p) = region.players.get(&id)
                    {
                        let mut next = p.experience;
                        next.pay_enchantment(button + 1);
                        if crate::plugin::experience_change(
                            &mut region.plugins,
                            region.global.time.0,
                            p,
                            next,
                        ) {
                            resend(region, id, station);
                            region.menus.insert(id, menu);
                            return;
                        }
                    }
                    let seed = region
                        .players
                        .get_mut(&id)
                        .map(|player| player.on_enchantment_performed(button + 1))
                        .unwrap_or_else(|| {
                            station
                                .data
                                .get(enchantment::SEED_SLOT)
                                .copied()
                                .unwrap_or(0)
                        });
                    station.click_enchantment(button, seed, &list, Some(&region.chunks));
                    record_enchanted_item(region, id, station.slots[0].item, button + 1);
                }
                station.broadcast();
            }
            roll_world_effects(region, id, station);
        } else if region.hook_mask
            & ((1 << mc_bamboo_plugin::abi::STONECUTTER_SELECT)
                | (1 << mc_bamboo_plugin::abi::LOOM_SELECT))
            != 0
            && station.rejects_selection(region, id, button)
        {
            station.send_all();
        } else if station.click_button(button) {
            station.broadcast();
        }
        let packets = std::mem::take(&mut station.packets);
        let container_id = station.container_id;
        send_outgoing(region, id, container_id, packets);
    }
    region.menus.insert(id, menu);
}

/// `handleRenameItem`：只有当前打开的、有效的铁砧菜单才处理。
pub(crate) fn on_rename(region: &mut Region, id: PlayerId, name: &str) {
    if spectator(region, id) {
        return;
    }
    let Some(mut menu) = region.menus.remove(&id) else {
        return;
    };
    if let Some(station) = menu.station.as_mut() {
        if station.kind == Kind::Anvil && station.still_valid(region, id) {
            station.set_item_name(name);
            if matches!(station.preview, Preview::Pending(_))
                && let Some(player) = region.players.get(&id)
            {
                station.finish_preview(&region.plugins, region.global.time.0, player);
            }
            let packets = std::mem::take(&mut station.packets);
            let container_id = station.container_id;
            send_outgoing(region, id, container_id, packets);
        } else {
            debug!(player = id.0, "ignoring a rename for another menu");
        }
    }
    region.menus.insert(id, menu);
}

/// `ServerGamePacketListenerImpl.handleSetBeaconPacket` + `BeaconMenu.updateEffects`。
///
/// 校验菜单有效、付款槽有物品且效果对当前塔层数合法。不合法时照官方 26.3 断开连接
/// （`multiplayer.disconnect.generic`）；合法时写入主/副效果（播 `block.beacon.power_select`）、
/// 消耗付款槽 1 个物品并标脏区块。
///
/// `handleSetBeaconPacket` + `BeaconMenu.updateEffects`. Disconnects with
/// `multiplayer.disconnect.generic` on invalid effects or missing payment, matching vanilla 26.3.
pub(crate) fn on_set_beacon(
    region: &mut Region,
    id: PlayerId,
    primary: Option<i32>,
    secondary: Option<i32>,
) {
    let is_beacon = region.menus.get(&id).is_some_and(|menu| {
        menu.station
            .as_ref()
            .is_some_and(|station| station.kind == Kind::Beacon)
    });
    if !is_beacon {
        return;
    }
    let valid = region.menus.get(&id).is_some_and(|menu| {
        menu.station
            .as_ref()
            .is_some_and(|station| station.still_valid(region, id))
    });
    if !valid {
        debug!(player = id.0, "player interacted with invalid beacon menu");
        return;
    }
    let Some(mut menu) = region.menus.remove(&id) else {
        return;
    };
    let mut kicked = false;
    if let Some(station) = menu.station.as_mut() {
        pull_machine(region, station);
        let levels = station.data.first().copied().unwrap_or(0);
        let has_payment = !station.slots[0].is_empty();
        if !has_payment || !validate_effects(primary, secondary, levels) {
            warn!(player = id.0, "player tried to set invalid beacon effects");
            region.links.kick(
                id,
                &Component::translate("multiplayer.disconnect.generic", []),
            );
            kicked = true;
        } else {
            let pos = station.pos;
            let effects = {
                let (mut level, ticks) = region.block_level();
                let mut world = World::new(&mut level, ticks);
                let _ = world.with_block_entity::<BeaconBlockEntity, _>(pos, |entity, world| {
                    entity.set_data(DATA_PRIMARY, encode_effect(primary), Some(world));
                    entity.set_data(DATA_SECONDARY, encode_effect(secondary), None);
                });
                world.drain_effects()
            };
            crate::interaction::send_effects(region, None, &effects);
            station.slots[0].count -= 1;
            if station.slots[0].count <= 0 {
                station.slots[0] = ItemStack::empty();
            }
            region.touch(pos);
            crate::block_items::refresh_update_tag(region, pos);
            pull_machine(region, station);
            station.broadcast();
            let packets = std::mem::take(&mut station.packets);
            let container_id = station.container_id;
            send_outgoing(region, id, container_id, packets);
        }
    }
    if !kicked {
        region.menus.insert(id, menu);
    }
}

pub(crate) fn tick_menu(region: &mut Region, id: PlayerId) {
    let Some(mut menu) = region.menus.remove(&id) else {
        return;
    };
    if let Some(station) = menu.station.as_mut() {
        if let Some(player) = region.players.get(&id) {
            let selected = player.inventory.selected;
            let slots = player.inventory.slots.clone();
            station.load_player(&slots, selected);
        }
        pull_machine(region, station);
        station.broadcast();
        let packets = std::mem::take(&mut station.packets);
        let container_id = station.container_id;
        send_outgoing(region, id, container_id, packets);
    }
    region.menus.insert(id, menu);
}

pub(crate) fn finish(region: &mut Region, id: PlayerId, menu: &mut Menu, how: super::GiveBack) {
    let Some(mut station) = menu.station.take() else {
        return;
    };
    if !station.carried.is_empty() {
        super::give_back(region, id, std::mem::take(&mut station.carried), how);
    }
    if station.kind == Kind::Beacon && !station.slots[0].is_empty() {
        // 官方 `BeaconMenu.removed`：付款槽里没花掉的物品直接掉在脚下（`player.drop(stack, false)`）。
        // Official `BeaconMenu.removed` drops any unspent payment item via `player.drop(stack, false)`.
        crate::drops::spawn_throw(region, id, std::mem::take(&mut station.slots[0]));
    }
    for stack in station.grids_to_return() {
        super::give_back(region, id, stack, how);
    }
}

/// 官方 `InventoryMenu.removed`：关物品栏或者玩家离开时，先把光标上的东西放回背包，
/// 再把 2×2 里的材料放回去。结果预览丢掉。合成格动过就把这五格发回客户端：客户端关界面时
/// 不清自己的合成格。
///
/// Vanilla `InventoryMenu.removed`, on closing the inventory or leaving: the carried stack
/// goes back into the inventory first, then the 2×2 ingredients. The result preview is
/// discarded. When the grid changed its five slots are sent back, because the client does
/// not clear its own crafting grid when the screen closes.
///
/// `how` 是 `dropOrPlaceInInventory` 的两条路：玩家已移除或已断开时东西掉在地上。
///
/// `how` picks between the two paths of `dropOrPlaceInInventory`: for a removed or
/// disconnected player the stacks are dropped on the ground.
pub(crate) fn return_player_grid(region: &mut Region, id: PlayerId, how: super::GiveBack) {
    let (carried, stacks, grid_changed) = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        let carried = std::mem::take(&mut player.inventory_cursor.carried);
        let grid_changed = player.inventory.slots[..5]
            .iter()
            .any(|stack| !stack.is_empty());
        let stacks: Vec<_> = (1..5)
            .map(|slot| std::mem::take(&mut player.inventory.slots[slot]))
            .collect();
        player.inventory.slots[0] = ItemStack::empty();
        player.inventory_cursor.quickcraft_status = 0;
        player.inventory_cursor.quickcraft_slots.clear();
        (carried, stacks, grid_changed)
    };
    super::give_back(region, id, carried, how);
    for stack in stacks {
        super::give_back(region, id, stack, how);
    }
    if grid_changed && let Some(player) = region.players.get_mut(&id) {
        for slot in 0..5 {
            crate::inventory::send_slot(player, &mut region.links, slot);
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::items;

    use super::*;

    fn stack(item: i32, count: i32) -> ItemStack {
        ItemStack::new(item, count)
    }

    /// `ArmorSlot.mayPickup`：玩家物品栏的胸甲格放着绑定诅咒的胸甲，生存拿不下来，创造能拿；
    /// 没有诅咒的胸甲照常拿。
    ///
    /// `ArmorSlot.mayPickup`: a binding-cursed chestplate in the inventory's chest slot stays
    /// put in survival and comes off in creative; an uncursed one comes off as usual.
    #[test]
    fn binding_curse_keeps_armour_in_its_inventory_slot() {
        use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
        let binding = mc_bamboo_data::registries::SYNCED_REGISTRIES
            .iter()
            .find(|registry| registry.name == "minecraft:enchantment")
            .and_then(|registry| {
                registry
                    .entries
                    .iter()
                    .position(|entry| *entry == "minecraft:binding_curse")
            })
            .expect("binding_curse id") as i32;
        let mut patch = ComponentPatch::new();
        patch.put(
            mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
            PatchEntry::Set(ComponentValue::Enchantments(vec![(binding, 1)])),
        );
        let (added, removed) = patch.to_opaque();
        let cursed = ItemStack {
            item: items::IRON_CHESTPLATE,
            count: 1,
            added,
            removed,
            bundle_selected: None,
        };
        let mut station = Station::create(Kind::Inventory, 0, BlockPos::new(0, 0, 0));
        station.slots[6] = cursed;
        assert!(!station.may_pickup(6), "生存拿不下绑定诅咒的胸甲");
        station.creative = true;
        assert!(station.may_pickup(6), "创造模式能拿");
        station.creative = false;
        station.slots[6] = stack(items::IRON_CHESTPLATE, 1);
        assert!(station.may_pickup(6), "没诅咒的胸甲照常拿");
    }

    #[test]
    fn crafting_table_makes_planks_from_one_log() {
        let mut station = Station::create(Kind::Crafting, 1, BlockPos::new(0, 0, 0));
        station.set_by_player(1, stack(items::OAK_LOG, 1));
        assert_eq!(station.slots[0].item, items::OAK_PLANKS);
        assert_eq!(station.slots[0].count, 4);
    }

    #[test]
    fn shift_click_crafts_every_log() {
        let mut station = Station::create(Kind::Crafting, 1, BlockPos::new(0, 0, 0));
        station.set_by_player(1, stack(items::OAK_LOG, 2));
        station.click(0, 0, ContainerInput::QuickMove);
        assert!(station.slots[0].is_empty());
        assert!(station.slots[1].is_empty());
        assert_eq!(station.slots[45].item, items::OAK_PLANKS);
        assert_eq!(station.slots[45].count, 8);
    }

    #[test]
    fn right_click_takes_the_whole_result() {
        let mut station = Station::create(Kind::Crafting, 1, BlockPos::new(0, 0, 0));
        station.set_by_player(1, stack(items::OAK_LOG, 1));
        station.click(0, 1, ContainerInput::Pickup);
        assert_eq!(station.carried.item, items::OAK_PLANKS);
        assert_eq!(station.carried.count, 4);
        assert!(station.slots[1].is_empty());
        assert!(station.slots[0].is_empty());
    }

    #[test]
    fn a_loom_adds_one_layer_and_consumes_the_banner_and_dye() {
        let mut station = Station::create(Kind::Loom, 1, BlockPos::new(0, 0, 0));
        station.set_by_player(0, stack(items::WHITE_BANNER, 2));
        station.set_by_player(1, stack(items::WHITE_DYE, 2));
        assert_eq!(station.data[0], -1);
        assert!(station.slots[3].is_empty());
        assert!(station.click_button(0));
        assert_eq!(station.data[0], 0);
        assert_eq!(loom::layer_count(&station.slots[3]), 1);
        station.click(3, 0, ContainerInput::Pickup);
        assert_eq!(station.slots[0].count, 1);
        assert_eq!(station.slots[1].count, 1);
        assert_eq!(loom::layer_count(&station.carried), 1);
        // 旗帜和染料都还剩，`slotsChanged` 会再做一份结果。
        // Banner and dye both remain, so `slotsChanged` builds another result.
        assert_eq!(loom::layer_count(&station.slots[3]), 1);
    }

    #[test]
    fn six_banner_layers_clear_the_loom_selection() {
        let mut station = Station::create(Kind::Loom, 1, BlockPos::new(0, 0, 0));
        station.set_by_player(0, stack(items::WHITE_BANNER, 1));
        station.set_by_player(1, stack(items::WHITE_DYE, 1));
        assert!(station.click_button(0));
        let dye = station.slots[1].clone();
        let pattern = station.patterns[0];
        let mut banner = stack(items::WHITE_BANNER, 1);
        for _ in 0..loom::MAX_LAYERS {
            banner = loom::with_layer(&banner, &dye, pattern);
        }
        station.set_by_player(0, banner);
        assert_eq!(station.data[0], -1);
        assert!(station.slots[3].is_empty());
    }

    #[test]
    fn a_grindstone_stacks_two_sticks_and_clears_both_inputs() {
        let mut station = Station::create(Kind::Grindstone, 1, BlockPos::new(0, 0, 0));
        station.set_by_player(0, stack(items::STICK, 1));
        station.set_by_player(1, stack(items::STICK, 1));
        assert_eq!(station.slots[2].item, items::STICK);
        assert_eq!(station.slots[2].count, 2);
        station.click(2, 1, ContainerInput::Pickup);
        assert_eq!(station.carried.count, 1);
        assert!(station.slots[0].is_empty());
        assert!(station.slots[1].is_empty());
        assert!(station.slots[2].is_empty());
        assert!(station.awards.is_empty());
    }

    #[test]
    fn beacon_payment_slot_accepts_only_single_payment_item() {
        let mut station = Station::create(Kind::Beacon, 1, BlockPos::new(0, 0, 0));
        assert_eq!(station.slots.len(), 37);
        assert_eq!(station.data.len(), 3);
        assert!(station.may_place(0, &stack(items::IRON_INGOT, 1)));
        assert!(station.may_place(0, &stack(items::DIAMOND, 1)));
        assert!(station.may_place(0, &stack(items::NETHERITE_INGOT, 1)));
        assert!(!station.may_place(0, &stack(items::STONE, 1)));

        // Shift 点击多于 1 个铁锭不进付款槽，而是移到快捷栏。
        station.slots[1] = stack(items::IRON_INGOT, 2);
        station.click(1, 0, ContainerInput::QuickMove);
        assert!(station.slots[0].is_empty());
        assert_eq!(station.slots[28].item, items::IRON_INGOT);
        assert_eq!(station.slots[28].count, 2);

        // Shift 点击单个铁锭进付款槽。
        station.slots[2] = stack(items::EMERALD, 1);
        station.click(2, 0, ContainerInput::QuickMove);
        assert_eq!(station.slots[0].item, items::EMERALD);
        assert_eq!(station.slots[0].count, 1);
        assert!(station.slots[2].is_empty());

        // Shift 点击付款槽退回玩家物品栏。
        station.click(0, 0, ContainerInput::QuickMove);
        assert!(station.slots[0].is_empty());
        assert_eq!(station.slots[36].item, items::EMERALD);
    }

    /// 玩家脚下那一格，世界效果都在这里落地，声音和事件一定听得到。
    fn station_at_player(
        server: &mut crate::world::tests::Harness,
        client: &crate::world::tests::Client,
        kind: Kind,
        effects: &[WorldEffect],
    ) -> Station {
        let pos = BlockPos::containing(server.region().players[&client.id].position());
        let mut station = Station::create(kind, 1, pos);
        station.effects.extend_from_slice(effects);
        station
    }

    /// 收到的 `level_event` 编号和 `sound` 的音效 ID（线上是 ID 加一）。
    fn world_feedback(
        server: &mut crate::world::tests::Harness,
        client: &crate::world::tests::Client,
    ) -> (Vec<i32>, Vec<i32>) {
        use mc_bamboo_data::packets::play::clientbound;
        use mc_bamboo_protocol::codec::Reader;
        server.tick();
        let frames = client.take_frames();
        let events = crate::world::tests::frames_with_id(&frames, clientbound::LEVEL_EVENT)
            .into_iter()
            .filter_map(|frame| Reader::new(&frame.body).i32().ok())
            .collect();
        let sounds = crate::world::tests::frames_with_id(&frames, clientbound::SOUND)
            .into_iter()
            .filter_map(|frame| Reader::new(&frame.body).varint().ok())
            .map(|holder| holder - 1)
            .collect();
        (events, sounds)
    }

    /// `SmithingMenu.onTake` 发 `levelEvent(1044)`；切石机、织布机的 `onTake` 放各自的取结果音，
    /// 同一刻按 `lastSoundTime` 只放一次。
    ///
    /// `SmithingMenu.onTake` sends `levelEvent(1044)`; the stonecutter and loom `onTake` play
    /// their take sounds, once per tick by `lastSoundTime`.
    #[test]
    fn smithing_stonecutter_and_loom_takes_reach_the_world() {
        let mut server = crate::world::tests::Harness::new(2);
        let client = server.join_and_settle("Kitten");
        client.discard_frames();

        let mut smithing = station_at_player(
            &mut server,
            &client,
            Kind::Smithing,
            &[WorldEffect::Smithing],
        );
        roll_world_effects(server.region(), client.id, &mut smithing);
        assert_eq!(world_feedback(&mut server, &client), (vec![1044], vec![]));

        let stonecutter_sound =
            i32::from(sounds::sound_event("minecraft:ui.stonecutter.take_result"));
        let mut stonecutter = station_at_player(
            &mut server,
            &client,
            Kind::Stonecutter,
            &[WorldEffect::Stonecutter, WorldEffect::Stonecutter],
        );
        roll_world_effects(server.region(), client.id, &mut stonecutter);
        assert_eq!(
            world_feedback(&mut server, &client),
            (vec![], vec![stonecutter_sound])
        );

        let loom_sound = i32::from(sounds::sound_event("minecraft:ui.loom.take_result"));
        let mut loom = station_at_player(&mut server, &client, Kind::Loom, &[WorldEffect::Loom]);
        roll_world_effects(server.region(), client.id, &mut loom);
        assert_eq!(
            world_feedback(&mut server, &client),
            (vec![], vec![loom_sound])
        );
    }

    /// `AnvilMenu.onTake`：创造模式不从玩家随机源取数，铁砧也就不会坏，只发 1030；生存模式取
    /// 一次 `nextFloat`。
    ///
    /// `AnvilMenu.onTake`: creative draws nothing from the player's random, so the anvil never
    /// breaks and only 1030 goes out; survival draws one `nextFloat`.
    #[test]
    fn creative_anvil_takes_never_draw_or_damage() {
        let mut server = crate::world::tests::Harness::new(2);
        let client = server.join_and_settle("Kitten");
        let pos = BlockPos::containing(server.region().players[&client.id].position());
        server.region().chunks.set_block(pos, blocks::ANVIL);
        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("玩家在")
            .game_mode = GameMode::Creative;
        client.discard_frames();
        let before = server.region().players[&client.id].random;
        for _ in 0..50 {
            let mut anvil = Station::create(Kind::Anvil, 1, pos);
            anvil.effects.push(WorldEffect::Anvil);
            roll_world_effects(server.region(), client.id, &mut anvil);
        }
        assert_eq!(server.region().players[&client.id].random, before);
        assert_eq!(server.region().chunks.block(pos), Some(blocks::ANVIL));
        assert_eq!(world_feedback(&mut server, &client).0, vec![1030; 50]);

        server
            .region()
            .players
            .get_mut(&client.id)
            .expect("玩家在")
            .game_mode = GameMode::Survival;
        let mut expected = server.region().players[&client.id].random;
        let breaks = expected.next_float() < 0.12;
        let mut anvil = Station::create(Kind::Anvil, 1, pos);
        anvil.effects.push(WorldEffect::Anvil);
        roll_world_effects(server.region(), client.id, &mut anvil);
        assert_eq!(server.region().players[&client.id].random, expected);
        assert_eq!(
            server.region().chunks.block(pos) == Some(blocks::ANVIL),
            !breaks
        );
    }

    /// 每个附魔效果对应一次 `Stats.ENCHANT_ITEM`。
    ///
    /// Every enchant effect awards one `Stats.ENCHANT_ITEM`.
    #[test]
    fn each_enchant_awards_enchant_item_once() {
        let mut server = crate::world::tests::Harness::new(2);
        let client = server.join_and_settle("Kitten");
        let mut station = Station::create(Kind::Enchantment, 1, BlockPos::new(0, 0, 0));
        station.effects.push(WorldEffect::Enchant);
        station.effects.push(WorldEffect::Cartography);
        station.effects.push(WorldEffect::Enchant);
        award_enchant_item(server.region(), client.id, &station);
        assert_eq!(
            server.region().players[&client.id]
                .item_use_stats
                .custom(mc_bamboo_data::registries::custom_stat::ENCHANT_ITEM),
            2
        );
    }
}
