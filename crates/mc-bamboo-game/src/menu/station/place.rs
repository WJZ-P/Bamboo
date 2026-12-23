//! 点配方自动摆料：官方 `RecipeBookMenu.handlePlacement` 和 `ServerPlaceRecipe`。
//!
//! 玩家 2×2、工作台和三种熔炉是官方的 `RecipeBookMenu`。摆料先看背包加格子里的东西够不够
//! （`StackedItemContents` 的配料选择），够就清空格子再从背包按格子搬；不够就清空格子，让客户端
//! 画虚影（`place_ghost_recipe`）。按住 Shift 摆能摆的最多份。
//!
//! Placing a recipe from the recipe book: official `RecipeBookMenu.handlePlacement` and
//! `ServerPlaceRecipe`. The player 2×2, the crafting table and the three furnaces are
//! official `RecipeBookMenu`s. If the inventory plus the grid hold enough (the
//! `StackedItemContents` picker), the grid is cleared and refilled from the inventory;
//! otherwise the grid is cleared and the client draws a ghost recipe. Shift places as many
//! sets as possible.

use mc_bamboo_data::{Recipe, registries::data_component_type};
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, defaults, validate},
    item::ItemStack,
};
use mc_bamboo_recipes::{
    CraftingInput, Placement, RecipeInput, StackedContents, grid_walk, placement,
};

use super::{Kind, Outgoing, Station, flush_machine, pull_machine, send_outgoing, split};
use crate::{inbound::PlayerId, recipe_book::RecipeSet, region::Region};

/// 先发的包、之后要做的、后发的包。 / Packets now, what to do next, and packets after it.
type Placed = (Vec<Outgoing>, PostPlace, Vec<Outgoing>);

/// 官方 `RecipeBookMenu.PostPlaceAction`。
///
/// Official `RecipeBookMenu.PostPlaceAction`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PostPlace {
    Nothing,
    PlaceGhostRecipe,
}

/// 摆料用的格子：宽、高、输入格（官方 `inputGridSlots`）和要清的格（`slotsToClear`）。
///
/// The placement grid: width, height, input slots (official `inputGridSlots`) and the
/// slots to clear (`slotsToClear`).
#[derive(Debug, Clone, Copy)]
struct Grid {
    width: i32,
    height: i32,
    inputs: &'static [usize],
    clear: &'static [usize],
}

impl Kind {
    /// 官方 `RecipeBookMenu` 的三种：`InventoryMenu`、`CraftingMenu`、`AbstractFurnaceMenu`
    /// （输入格一格，清的是输入格和结果格）。别的菜单不能摆配方。
    ///
    /// The three official `RecipeBookMenu`s: `InventoryMenu`, `CraftingMenu` and
    /// `AbstractFurnaceMenu` (one input slot; clearing hits the input and the result).
    /// Other menus cannot place recipes.
    fn recipe_grid(self) -> Option<Grid> {
        match self {
            Kind::Inventory => Some(Grid {
                width: 2,
                height: 2,
                inputs: &[1, 2, 3, 4],
                clear: &[1, 2, 3, 4],
            }),
            Kind::Crafting => Some(Grid {
                width: 3,
                height: 3,
                inputs: &[1, 2, 3, 4, 5, 6, 7, 8, 9],
                clear: &[1, 2, 3, 4, 5, 6, 7, 8, 9],
            }),
            Kind::Furnace | Kind::BlastFurnace | Kind::Smoker => Some(Grid {
                width: 1,
                height: 1,
                inputs: &[0],
                clear: &[0, 2],
            }),
            _ => None,
        }
    }
}

/// 官方 `Inventory.isUsableForCrafting`：没损坏、没附魔、没改名的才拿来合成。
///
/// Official `Inventory.isUsableForCrafting`: only undamaged, unenchanted, unnamed stacks
/// are used for crafting.
fn usable_for_crafting(stack: &ItemStack) -> bool {
    if stack.is_damaged() {
        return false;
    }
    let patch = stack.patch();
    let enchanted = matches!(
        defaults::resolve(stack.item, &patch, data_component_type::ENCHANTMENTS),
        Some(ComponentValue::Enchantments(levels)) if !levels.is_empty()
    );
    !enchanted && defaults::resolve(stack.item, &patch, data_component_type::CUSTOM_NAME).is_none()
}

/// 官方 `StackedItemContents.accountStack`：一堆最多按它的堆叠上限算。
///
/// Official `StackedItemContents.accountStack`: a stack counts up to its max stack size.
fn account(stacked: &mut StackedContents, stack: &ItemStack) {
    if !stack.is_empty() {
        stacked.account(stack.item, stack.count.min(stack.max_stack_size()));
    }
}

/// 官方 `ServerPlaceRecipe.clampToMaxStackSize`：按每种要用的物品默认的堆叠上限收紧份数。
///
/// Official `ServerPlaceRecipe.clampToMaxStackSize`: clamp the set count by each picked
/// item's default max stack size.
fn clamp_to_max_stack_size(amount: i32, items: &[i32]) -> i32 {
    items.iter().fold(amount, |amount, &item| {
        amount.min(validate::max_stack_size(item, &ComponentPatch::default()))
    })
}

impl Station {
    /// 这个菜单是不是官方的 `RecipeBookMenu`。
    ///
    /// Whether this menu is an official `RecipeBookMenu`.
    pub(crate) fn is_recipe_book_menu(&self) -> bool {
        self.kind.recipe_grid().is_some()
    }

    /// `limited_crafting` 开着时换上玩家已知配方的拷贝，关着清掉。每次点击和摆料前调用。
    ///
    /// Install a copy of the player's known recipes while `limited_crafting` is on, clear it
    /// otherwise. Called before every click and placement.
    pub(crate) fn set_limited(&mut self, known: Option<&crate::recipe_book::RecipeSet>) {
        match known {
            Some(known) => match &mut self.limited {
                Some(current) => current.clone_from(known),
                None => self.limited = Some(known.clone()),
            },
            None => self.limited = None,
        }
    }

    /// 官方 `RecipeBookMenu.handlePlacement`。工作台摆的时候压住结果重算，摆完带着配方提示
    /// 算一次（`beginPlacingRecipe` / `finishPlacingRecipe`，无论摆没摆成）。
    ///
    /// Official `RecipeBookMenu.handlePlacement`. The crafting table holds back result
    /// recomputes while placing and computes once with the recipe hint afterwards
    /// (`beginPlacingRecipe` / `finishPlacingRecipe`, placed or not).
    pub(crate) fn place_recipe(&mut self, recipe: &Recipe, use_max_items: bool) -> PostPlace {
        let Some(grid) = self.kind.recipe_grid() else {
            return PostPlace::Nothing;
        };
        // 官方菜单把配方强转成 `CraftingRecipe` / `AbstractCookingRecipe`，类型不对时（只有
        // 不守规矩的客户端会发）处理包时抛异常断开连接；这里直接不理。
        // Official menus cast the recipe to `CraftingRecipe` / `AbstractCookingRecipe`; a
        // wrong type (only a misbehaving client sends one) throws while handling the packet
        // and disconnects. Bamboo just ignores it.
        let fits = if self.kind.is_furnace() {
            matches!(recipe.kind, mc_bamboo_data::RecipeKind::Cooking { .. })
        } else {
            recipe.recipe_type() == mc_bamboo_data::RecipeType::Crafting
        };
        if !fits {
            return PostPlace::Nothing;
        }
        let crafting = self.kind == Kind::Crafting;
        if crafting {
            self.placing_recipe = true;
        }
        let action = self.place_in_grid(grid, recipe, use_max_items);
        if crafting {
            self.placing_recipe = false;
            self.refresh_craft_hinted(self.recipes.by_key(recipe.id).as_ref());
        }
        action
    }

    /// 官方 `ServerPlaceRecipe.placeRecipe` 和 `tryPlaceRecipe`。创造模式不先试清格子
    /// （`allowDroppingItemsToClear`）。
    ///
    /// Official `ServerPlaceRecipe.placeRecipe` and `tryPlaceRecipe`. Creative skips the
    /// clear-grid test (`allowDroppingItemsToClear`).
    fn place_in_grid(&mut self, grid: Grid, recipe: &Recipe, use_max_items: bool) -> PostPlace {
        if !self.creative && !self.test_clear_grid(grid) {
            return PostPlace::Nothing;
        }
        let mut stacked = StackedContents::new();
        // 官方 `Inventory.fillStackedContents`：背包 36 格，只算能拿来合成的。
        // Official `Inventory.fillStackedContents`: the 36 inventory slots, usable ones only.
        for official in 0..36 {
            let stack = self.official_get(official);
            if usable_for_crafting(&stack) {
                account(&mut stacked, &stack);
            }
        }
        if self.kind.is_furnace() {
            // `AbstractFurnaceBlockEntity.fillStackedContents`：三格都算，不看能不能合成。
            // `AbstractFurnaceBlockEntity.fillStackedContents`: all three slots, unfiltered.
            for index in 0..3 {
                account(&mut stacked, &self.slots[index].clone());
            }
        } else {
            // `TransientCraftingContainer.fillStackedContents`：合成格，只算能拿来合成的。
            // `TransientCraftingContainer.fillStackedContents`: the grid, usable ones only.
            for &index in grid.inputs {
                let stack = self.slots[index].clone();
                if usable_for_crafting(&stack) {
                    account(&mut stacked, &stack);
                }
            }
        }
        let placement = placement(recipe);
        if !placement.is_impossible_to_place() && stacked.can_pick(&placement.ingredients, 1) {
            self.place_sets(grid, recipe, &placement, &mut stacked, use_max_items);
            PostPlace::Nothing
        } else {
            self.clear_grid(grid);
            PostPlace::PlaceGhostRecipe
        }
    }

    /// 官方 `ServerPlaceRecipe.placeRecipe(RecipeHolder, StackedItemContents)`。
    ///
    /// Official `ServerPlaceRecipe.placeRecipe(RecipeHolder, StackedItemContents)`.
    fn place_sets(
        &mut self,
        grid: Grid,
        recipe: &Recipe,
        placement: &Placement,
        stacked: &mut StackedContents,
        use_max_items: bool,
    ) {
        let matches = self.recipe_matches(grid, recipe);
        let biggest = stacked.try_pick_all(&placement.ingredients, i32::MAX);
        if matches {
            // 格子里已经是这个配方：哪一格再加一份就超过能做的份数或者堆叠上限，就不动。
            // The grid already holds this recipe: if any slot cannot take one more set
            // (craftable sets or its stack limit), nothing changes.
            for &index in grid.inputs {
                let stack = &self.slots[index];
                if !stack.is_empty() && biggest.min(stack.max_stack_size()) < stack.count + 1 {
                    return;
                }
            }
        }
        let amount = self.amount_to_craft(grid, biggest, matches, use_max_items);
        let Some(mut items) = stacked.try_pick(&placement.ingredients, amount) else {
            return;
        };
        let adjusted = clamp_to_max_stack_size(amount, &items);
        if adjusted != amount {
            match stacked.try_pick(&placement.ingredients, adjusted) {
                Some(picked) => items = picked,
                None => return,
            }
        }
        self.clear_grid(grid);
        for (ingredient, cell) in grid_walk(grid.width, grid.height, recipe, &placement.slots) {
            let (Ok(ingredient), Some(&slot)) =
                (usize::try_from(ingredient), grid.inputs.get(cell))
            else {
                continue;
            };
            let Some(&item) = items.get(ingredient) else {
                continue;
            };
            let mut remaining = adjusted;
            while remaining > 0 {
                match self.move_item_to_grid(slot, item, remaining) {
                    Some(left) => remaining = left,
                    None => break,
                }
            }
        }
    }

    /// 官方各菜单的 `recipeMatches`：合成格按 `CraftingInput`，熔炉看输入格。
    ///
    /// Each menu's official `recipeMatches`: the crafting grid as a `CraftingInput`, the
    /// furnace's input slot.
    fn recipe_matches(&self, grid: Grid, recipe: &Recipe) -> bool {
        if self.kind.is_furnace() {
            return RecipeInput::matches(&self.slots[0], recipe);
        }
        let width = grid.width as usize;
        let cells: Vec<ItemStack> = grid
            .inputs
            .iter()
            .map(|&index| self.slots[index].clone())
            .collect();
        CraftingInput::of(width, width, &cells).matches(recipe)
    }

    /// 官方 `ServerPlaceRecipe.calculateAmountToCraft`。
    ///
    /// Official `ServerPlaceRecipe.calculateAmountToCraft`.
    fn amount_to_craft(&self, grid: Grid, biggest: i32, matches: bool, use_max_items: bool) -> i32 {
        if use_max_items {
            return biggest;
        }
        if !matches {
            return 1;
        }
        let mut least = i32::MAX;
        for &index in grid.inputs {
            let stack = &self.slots[index];
            if !stack.is_empty() && least > stack.count {
                least = stack.count;
            }
        }
        // 官方：有东西才加一，`MAX_VALUE` 原样返回。
        // Official: plus one only when something was found; `MAX_VALUE` is returned as is.
        least.saturating_add(1)
    }

    /// 官方 `ServerPlaceRecipe.moveItemToGrid`：从背包里找一堆这种物品（格子里已经有东西时
    /// 还得同组件），拿走最多 `amount` 个，空格子 `set`，非空就直接加数量。返回还差几个，
    /// 找不到是 `None`。
    ///
    /// Official `ServerPlaceRecipe.moveItemToGrid`: find a stack of this item in the
    /// inventory (same components as a non-empty grid slot), take up to `amount`, `set` an
    /// empty slot or grow a filled one. Returns how many are still missing, `None` when none
    /// is found.
    fn move_item_to_grid(&mut self, slot: usize, item: i32, amount: i32) -> Option<i32> {
        let existing = self.slots[slot].clone();
        let official = (0..36).find(|&official| {
            let stack = self.official_get(official);
            !stack.is_empty()
                && stack.item == item
                && usable_for_crafting(&stack)
                && (existing.is_empty() || existing.is_same_item_same_components(&stack))
        })?;
        let mut source = self.official_get(official);
        // `removeItem` 拆走一部分，`removeItemNoUpdate` 整堆拿走。
        // `removeItem` splits part off; `removeItemNoUpdate` takes the whole stack.
        let taken = if amount < source.count {
            let taken = split(&mut source, amount);
            self.official_set(official, source);
            taken
        } else {
            self.official_set(official, ItemStack::empty());
            source
        };
        let count = taken.count;
        if existing.is_empty() {
            self.set_by_player(slot, taken);
        } else {
            // `ItemStack.grow`：不走 `setItem`，熔炉不重置进度。
            // `ItemStack.grow`: no `setItem`, so the furnace keeps its progress.
            self.slots[slot].count += count;
            if self.kind.is_furnace() {
                self.mark_content(slot);
            }
        }
        Some(amount - count)
    }

    /// 官方 `ServerPlaceRecipe.testClearGrid`：格子里的东西放不放得回背包。
    ///
    /// Official `ServerPlaceRecipe.testClearGrid`: whether the grid's contents fit back
    /// into the inventory.
    fn test_clear_grid(&self, grid: Grid) -> bool {
        let free = (0..36)
            .filter(|&official| self.official_get(official).is_empty())
            .count();
        let mut pending: Vec<ItemStack> = Vec::new();
        for &index in grid.inputs {
            let mut stack = self.slots[index].clone();
            if stack.is_empty() {
                continue;
            }
            let fits = self.remaining_slot(&stack).is_some();
            if fits {
                continue;
            }
            if pending.len() > free {
                return false;
            }
            for other in &mut pending {
                let max = other.max_stack_size();
                if other.is_same_item(&stack)
                    && other.count != max
                    && other.count + stack.count <= max
                {
                    other.count += stack.count;
                    stack.count = 0;
                    break;
                }
            }
            if stack.count <= 0 {
                continue;
            }
            if pending.len() < free {
                pending.push(stack);
                continue;
            }
            return false;
        }
        true
    }

    /// 官方 `ServerPlaceRecipe.clearGrid`：要清的格子逐格放回背包（放不下的掉在地上），剩下的
    /// 先 `set` 回格子，最后 `clearCraftingContent`。
    ///
    /// Official `ServerPlaceRecipe.clearGrid`: each slot to clear goes back into the
    /// inventory (what does not fit is dropped), the rest is `set` back, then
    /// `clearCraftingContent`.
    fn clear_grid(&mut self, grid: Grid) {
        for &index in grid.clear {
            let stack = self.slots[index].clone();
            let left = self.place_back_in_inventory(stack);
            self.set_by_player(index, left);
        }
        if self.kind.is_furnace() {
            // `AbstractFurnaceMenu`：要清的格子逐个 `set(EMPTY)`。
            // `AbstractFurnaceMenu`: each slot to clear is `set(EMPTY)`.
            for &index in grid.clear {
                self.set_by_player(index, ItemStack::empty());
            }
        } else {
            // `AbstractCraftingMenu`：合成格和结果格 `clearContent`，不通知菜单。
            // `AbstractCraftingMenu`: the grid and the result are `clearContent`ed without
            // notifying the menu.
            for &index in grid.inputs {
                self.slots[index] = ItemStack::empty();
            }
            self.slots[0] = ItemStack::empty();
        }
    }

    /// 官方 `Inventory.placeItemBackInInventory(stack, false, ...)`：先找同样东西还有余量的格，
    /// 再找空格，一次放进去这一格还装得下的；哪儿都放不下时整堆丢在地上（官方 `player.drop`），
    /// 这堆照样返回（官方随后把同一个对象 `set` 回格子）。
    ///
    /// Official `Inventory.placeItemBackInInventory(stack, false, ...)`: a slot with room
    /// for the same item first, then an empty slot, adding what that slot can take; with no
    /// room anywhere the stack is dropped (official `player.drop`) and still returned (vanilla
    /// then `set`s the same object back into the grid).
    fn place_back_in_inventory(&mut self, mut stack: ItemStack) -> ItemStack {
        while !stack.is_empty() {
            let Some(official) = self.remaining_slot(&stack).or_else(|| self.free_slot()) else {
                self.discard(stack.clone());
                return stack;
            };
            let room = stack.max_stack_size() - self.official_get(official).count;
            if room <= 0 {
                break;
            }
            let mut part = split(&mut stack, room);
            self.inventory_add_at(official, &mut part);
        }
        ItemStack::empty()
    }

    /// 官方 `Inventory.add(int, ItemStack)`：往给定的格子加，加不进去的部分官方也丢掉了。
    ///
    /// Official `Inventory.add(int, ItemStack)`: add into the given slot; whatever does not
    /// go in is lost there too.
    fn inventory_add_at(&mut self, official: usize, stack: &mut ItemStack) {
        if stack.is_empty() {
            return;
        }
        if stack.is_damaged() {
            self.official_set(official, std::mem::take(stack));
            return;
        }
        loop {
            let last = stack.count;
            stack.count = self.add_resource_to(official, stack);
            if stack.count <= 0 || stack.count >= last {
                break;
            }
        }
    }
}

/// 重放里摆一次配方之后发出的包，按先后。
///
/// The packets one replayed placement sends, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlacePacket {
    /// `container_set_slot`。
    Slot {
        state_id: i32,
        slot: i16,
        stack: ItemStack,
    },
    /// `container_set_content`。
    Content { state_id: i32 },
    /// `set_cursor_item`。
    Carried(ItemStack),
    /// `container_set_data`。
    Data { id: i16, value: i16 },
    /// `place_ghost_recipe` 的 `RecipeDisplay` 字节。
    ///
    /// The `RecipeDisplay` bytes of `place_ghost_recipe`.
    Ghost(Vec<u8>),
}

fn place_packets(packets: Vec<Outgoing>) -> impl Iterator<Item = PlacePacket> {
    packets.into_iter().map(|packet| match packet {
        Outgoing::Slot {
            state_id,
            slot,
            stack,
        } => PlacePacket::Slot {
            state_id,
            slot,
            stack,
        },
        Outgoing::Content { state_id, .. } => PlacePacket::Content { state_id },
        Outgoing::Carried(stack) => PlacePacket::Carried(stack),
        Outgoing::Data { id, value } => PlacePacket::Data { id, value },
    })
}

impl Station {
    /// 菜单对拍的一次摆料：和 [`place_in_inventory`] / [`place_in_menu`] 同样的先后，
    /// 当场的包、虚影、`broadcastChanges`。返回发出的包和丢在地上的物品堆。
    ///
    /// One placement for the menu oracle, in the order of [`place_in_inventory`] /
    /// [`place_in_menu`]: the immediate packets, the ghost, `broadcastChanges`. Returns the
    /// packets and the stacks dropped on the ground.
    pub(crate) fn replay_place(
        &mut self,
        display: &mc_bamboo_recipes::DisplayEntry,
        use_max_items: bool,
    ) -> (Vec<PlacePacket>, Vec<ItemStack>) {
        self.packets.clear();
        let Some(recipe) = mc_bamboo_recipes::RecipeManager::global()
            .all()
            .get(display.recipe)
        else {
            return (Vec::new(), Vec::new());
        };
        let action = self.place_recipe(recipe, use_max_items);
        let mut packets: Vec<PlacePacket> =
            place_packets(std::mem::take(&mut self.packets)).collect();
        if action == PostPlace::PlaceGhostRecipe {
            packets.push(PlacePacket::Ghost(display.display_bytes().to_vec()));
        }
        self.broadcast();
        packets.extend(place_packets(std::mem::take(&mut self.packets)));
        (packets, std::mem::take(&mut self.thrown))
    }
}

/// `limited_crafting` 开着时这名玩家已知配方的拷贝。
///
/// A copy of this player's known recipes while `limited_crafting` is on.
pub(crate) fn limited_for(region: &Region, id: PlayerId) -> Option<RecipeSet> {
    if !region
        .global
        .rules
        .bool(mc_bamboo_data::gamerules::LIMITED_CRAFTING)
    {
        return None;
    }
    region
        .players
        .get(&id)
        .map(|player| player.recipe_book.known().clone())
}

/// 摆完之后的发包：摆的过程中当场发的结果格（官方 `slotChangedCraftingGrid` 直接 `send`），
/// 要虚影时的 `place_ghost_recipe`（官方 `handlePlaceRecipe` 当场发），再是这一刻的
/// `broadcastChanges`。
///
/// The packets after placing: the result slots sent on the spot while placing (official
/// `slotChangedCraftingGrid` sends directly), `place_ghost_recipe` when a ghost is needed
/// (official `handlePlaceRecipe` sends it at once), then this tick's `broadcastChanges`.
fn send_placed(
    region: &mut Region,
    id: PlayerId,
    container_id: i32,
    placed: Placed,
    display: &[u8],
) {
    let (immediate, action, later) = placed;
    send_outgoing(region, id, container_id, immediate);
    if action == PostPlace::PlaceGhostRecipe {
        region.links.send(
            id,
            &mc_bamboo_protocol::packet::play::PlaceGhostRecipe {
                container_id,
                display,
            },
        );
    }
    send_outgoing(region, id, container_id, later);
}

/// 在玩家的 2×2 上摆配方（当前菜单就是物品栏菜单）。
///
/// Place a recipe on the player's 2×2 (the current menu is the inventory menu).
pub(crate) fn place_in_inventory(
    region: &mut Region,
    id: PlayerId,
    recipe: &Recipe,
    display: &[u8],
    use_max_items: bool,
) {
    let limited = limited_for(region, id);
    let (placed, thrown) = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        let mut station = Station::from_player(player, region.hook_mask);
        station.set_limited(limited.as_ref());
        let action = station.place_recipe(recipe, use_max_items);
        if matches!(station.preview, super::Preview::Pending(_)) {
            station.finish_preview(&region.plugins, region.global.time.0, player);
        }
        let immediate = std::mem::take(&mut station.packets);
        station.broadcast();
        let later = std::mem::take(&mut station.packets);
        station.write_player(&mut player.inventory);
        player.inventory.set_state_id(station.state_id);
        station.store_cursor(&mut player.inventory_cursor);
        (
            (immediate, action, later),
            std::mem::take(&mut station.thrown),
        )
    };
    send_placed(region, id, 0, placed, display);
    for stack in thrown {
        crate::drops::spawn_throw(region, id, stack);
    }
}

/// 在打开着的工作台或熔炉上摆配方。不是官方 `RecipeBookMenu` 的菜单什么也不做。
///
/// Place a recipe on the open crafting table or furnace. Menus that are not official
/// `RecipeBookMenu`s do nothing.
pub(crate) fn place_in_menu(
    region: &mut Region,
    id: PlayerId,
    recipe: &Recipe,
    display: &[u8],
    use_max_items: bool,
) {
    let limited = limited_for(region, id);
    let Some(mut menu) = region.menus.remove(&id) else {
        return;
    };
    let placed = menu
        .station
        .as_mut()
        .filter(|station| station.is_recipe_book_menu())
        .map(|station| {
            place_on_station(region, id, station, limited.as_ref(), recipe, use_max_items)
        });
    let container_id = menu.container_id;
    region.menus.insert(id, menu);
    if let Some((placed, thrown, changes)) = placed {
        send_placed(region, id, container_id, placed, display);
        for stack in thrown {
            crate::drops::spawn_throw(region, id, stack);
        }
        if let Some(changes) = changes {
            changes.report(region, id);
        }
    }
}

/// [`place_in_menu`] 的主体：照 `apply_click` 的顺序载入玩家和熔炉、摆、写回。
///
/// The body of [`place_in_menu`]: load the player and the furnace, place and write back,
/// in the order `apply_click` uses.
fn place_on_station(
    region: &mut Region,
    id: PlayerId,
    station: &mut Station,
    limited: Option<&RecipeSet>,
    recipe: &Recipe,
    use_max_items: bool,
) -> (Placed, Vec<ItemStack>, Option<super::super::Changes>) {
    if let Some(player) = region.players.get(&id) {
        station.creative = player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative;
        let (slots, selected) = (player.inventory.slots.clone(), player.inventory.selected);
        station.load_player(&slots, selected);
    }
    pull_machine(region, station);
    let stored = super::watched_storage(region, station);
    station.set_limited(limited);
    // 不借地图存档：摆好之后带着配方提示查结果，提示的配方是配方书里的（不读地图比例）；
    // 只读地图的特殊配方（地图放大）不会因为摆料出现在格子里。这样摆料只碰这个岛。
    // No map store borrow: the lookup after placing carries the book recipe as its hint,
    // which never reads map scales, and placing never leaves a map-extending grid. So
    // placing only touches this island.
    let action = station.place_recipe(recipe, use_max_items);
    if matches!(station.preview, super::Preview::Pending(_))
        && let Some(player) = region.players.get(&id)
    {
        station.finish_preview(&region.plugins, region.global.time.0, player);
    }
    let immediate = std::mem::take(&mut station.packets);
    if let Some(player) = region.players.get_mut(&id) {
        station.write_player(&mut player.inventory);
    }
    flush_machine(region, id, station);
    pull_machine(region, station);
    station.broadcast();
    let later = std::mem::take(&mut station.packets);
    (
        (immediate, action, later),
        std::mem::take(&mut station.thrown),
        stored.map(|stored| super::storage_changes(station, &stored)),
    )
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::items;
    use mc_bamboo_recipes::RecipeManager;

    use super::*;
    use crate::menu::station::{StationSnapshot, WorkKind, prepare_replay};

    fn stack(item: i32, count: i32) -> ItemStack {
        ItemStack::new(item, count)
    }

    fn recipe(id: &str) -> &'static Recipe<'static> {
        RecipeManager::global().recipe(id).expect(id)
    }

    /// 官方 `Inventory` 下标的背包，转成重放用的 46 格菜单布局。
    fn station(kind: WorkKind, inventory: &[(usize, ItemStack)], creative: bool) -> Station {
        let mut slots = vec![ItemStack::empty(); 46];
        for (official, stack) in inventory {
            let menu = if *official < 9 {
                36 + official
            } else {
                *official
            };
            slots[menu] = stack.clone();
        }
        prepare_replay(
            kind,
            &slots,
            &[],
            &[],
            creative,
            crate::menu::replay::ReplayWorld::default(),
        )
    }

    fn view(station: &Station) -> StationSnapshot {
        station.replay_view()
    }

    /// 工作台摆木板：一块原木摆进中间一格，原木从快捷栏拿走。
    #[test]
    fn a_crafting_table_places_one_set_from_the_inventory() {
        let mut table = station(WorkKind::Crafting, &[(0, stack(items::OAK_LOG, 3))], false);
        let action = table.place_recipe(recipe("minecraft:oak_planks"), false);
        assert_eq!(action, PostPlace::Nothing);
        let after = view(&table);
        // 一格的无序配方从左上开始铺。
        assert_eq!(after.slots[1], stack(items::OAK_LOG, 1));
        assert_eq!(after.slots[0], stack(items::OAK_PLANKS, 4));
        assert_eq!(after.slots[37], stack(items::OAK_LOG, 2));
        // 再点一次：格子里已经是这个配方，加一份。
        table.place_recipe(recipe("minecraft:oak_planks"), false);
        assert_eq!(view(&table).slots[1], stack(items::OAK_LOG, 2));
        // Shift：能摆几份摆几份。
        table.place_recipe(recipe("minecraft:oak_planks"), true);
        assert_eq!(view(&table).slots[1], stack(items::OAK_LOG, 3));
        assert!(view(&table).slots[37].is_empty());
    }

    /// 材料不够：格子清空放回背包，回虚影。
    #[test]
    fn missing_ingredients_clear_the_grid_and_ask_for_a_ghost() {
        let mut inventory = station(WorkKind::Inventory, &[(0, stack(items::STICK, 1))], false);
        inventory.set_by_player(1, stack(items::OAK_LOG, 1));
        let action = inventory.place_recipe(recipe("minecraft:torch"), false);
        assert_eq!(action, PostPlace::PlaceGhostRecipe);
        let after = view(&inventory);
        assert!(after.slots[1..5].iter().all(ItemStack::is_empty));
        assert!(after.slots[0].is_empty());
        // 原木回到第一个空格（背包第 9 格之前先找快捷栏有余量的，没有就找空格：快捷栏 1）。
        assert_eq!(after.slots[37], stack(items::OAK_LOG, 1));
    }

    /// 类型不对的配方（工作台配方给熔炉、烧炼配方给工作台）什么也不动。
    ///
    /// A recipe of the wrong type changes nothing.
    #[test]
    fn recipes_of_the_wrong_type_are_ignored() {
        let mut furnace = station(WorkKind::Furnace, &[(0, stack(items::OAK_LOG, 3))], false);
        let before = view(&furnace);
        let action = furnace.place_recipe(recipe("minecraft:oak_planks"), false);
        assert_eq!(action, PostPlace::Nothing);
        assert_eq!(view(&furnace).slots, before.slots);
        assert_eq!(view(&furnace).state_id, before.state_id);
        let mut table = station(WorkKind::Crafting, &[(0, stack(items::RAW_IRON, 3))], false);
        let before = view(&table);
        let action =
            table.place_recipe(recipe("minecraft:iron_ingot_from_smelting_raw_iron"), false);
        assert_eq!(action, PostPlace::Nothing);
        assert_eq!(view(&table).slots, before.slots);
        assert_eq!(view(&table).state_id, before.state_id);
    }

    /// 熔炉摆料：输入格是原料，结果格清回背包。
    #[test]
    fn a_furnace_places_its_input_and_clears_the_result() {
        let mut furnace = station(WorkKind::Furnace, &[(5, stack(items::RAW_IRON, 10))], false);
        furnace.set_by_player(2, stack(items::IRON_INGOT, 3));
        let action =
            furnace.place_recipe(recipe("minecraft:iron_ingot_from_smelting_raw_iron"), true);
        assert_eq!(action, PostPlace::Nothing);
        let after = view(&furnace);
        assert_eq!(after.slots[0], stack(items::RAW_IRON, 10));
        assert!(after.slots[2].is_empty());
        // 熔炉的玩家格从 3 开始：快捷栏 0 是 30，背包第一格是 3。
        assert_eq!(after.slots[30], stack(items::IRON_INGOT, 3));
    }
}
