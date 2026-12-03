//! 结果格的 `crafted` 统计：官方 `ResultSlot` / `FurnaceResultSlot` 的 `removeCount` 和
//! `checkTakeAchievements`，以及切石机、锻造台 `onTake` 里的 `onCraftedBy`。
//!
//! The `crafted` statistic of result slots: the `removeCount` and `checkTakeAchievements`
//! of official `ResultSlot` / `FurnaceResultSlot`, plus the `onCraftedBy` in the
//! stonecutter and smithing table `onTake`.

use mc_bamboo_protocol::item::ItemStack;

use super::{Role, Station};
use crate::{
    inbound::PlayerId,
    region::Region,
    stats::{Stat, StatKind},
};

/// 官方 `ItemStack.getItem()` / `getCount()`：空堆是 `AIR` 和 0。
///
/// Official `ItemStack.getItem()` / `getCount()`: an empty stack is `AIR` with count 0.
fn item_and_count(stack: &ItemStack) -> (i32, i32) {
    if stack.is_empty() {
        (mc_bamboo_data::items::AIR, 0)
    } else {
        (stack.item, stack.count)
    }
}

impl Station {
    /// 这一格是不是带 `removeCount` 的结果格：工作台和玩家 2×2 的 `ResultSlot`、熔炉系列
    /// 的 `FurnaceResultSlot`（第 2 格）。
    ///
    /// Whether this slot keeps a `removeCount`: the `ResultSlot` of the crafting table and
    /// the player 2×2, and the `FurnaceResultSlot` (slot 2) of the furnace family.
    fn counts_removals(&self, index: usize) -> bool {
        match self.role(index) {
            Role::CraftResult => true,
            Role::Machine => self.kind.is_furnace() && index == 2,
            _ => false,
        }
    }

    /// `ResultSlot.remove` / `FurnaceResultSlot.remove`：`removeCount += min(amount, count)`。
    /// 工作台的结果容器一次拿走整堆，加的却是请求的数量。
    ///
    /// `ResultSlot.remove` / `FurnaceResultSlot.remove`: `removeCount += min(amount,
    /// count)`. The crafting result container hands over the whole stack, yet the
    /// requested amount is what gets added.
    pub(super) fn count_removal(&mut self, index: usize, amount: i32) {
        let current = &self.slots[index];
        if !current.is_empty() && self.counts_removals(index) {
            self.remove_count += amount.min(current.count);
        }
    }

    /// `AbstractContainerMenu` 交换键分支里的 `target.onSwapCraft(count)`。
    ///
    /// The `target.onSwapCraft(count)` of the swap branch in `AbstractContainerMenu`.
    pub(super) fn on_swap_craft(&mut self, index: usize, count: i32) {
        if self.role(index) == Role::CraftResult {
            self.remove_count += count;
        }
    }

    /// `onQuickCraft(original, count)`：先加 `removeCount`，再 `checkTakeAchievements(original)`。
    ///
    /// `onQuickCraft(original, count)`: add to `removeCount`, then
    /// `checkTakeAchievements(original)`.
    pub(super) fn quick_craft_stats(&mut self, index: usize, original: &ItemStack, count: i32) {
        if self.counts_removals(index) {
            self.remove_count += count;
            self.check_take_achievements(index, original);
        }
    }

    /// `onTake` 里记 `crafted` 的那一步：工作台和熔炉走 `checkTakeAchievements`，切石机和
    /// 锻造台直接 `carried.onCraftedBy(player, carried.getCount())`。
    ///
    /// The `crafted` step of `onTake`: crafting and furnaces go through
    /// `checkTakeAchievements`, the stonecutter and the smithing table call
    /// `carried.onCraftedBy(player, carried.getCount())` directly.
    pub(super) fn take_stats(&mut self, index: usize, carried: &ItemStack) {
        match self.role(index) {
            // 切石机 / 锻造台的 `onTake`：`onCraftedBy` 之后 `awardUsedRecipes(getRelevantItems())`，
            // 相关物品是切石机的输入格、锻造台的三格输入，都还没扣。
            // The stonecutter / smithing `onTake`: `awardUsedRecipes(getRelevantItems())` after
            // `onCraftedBy`; the relevant items are the stonecutter input and the three
            // smithing inputs, not yet shrunk.
            Role::StoneResult | Role::SmithResult => {
                let (item, count) = item_and_count(carried);
                self.crafted.push((item, count));
                let inputs = if self.role(index) == Role::StoneResult {
                    1
                } else {
                    3
                };
                let items = self.slots[..inputs].to_vec();
                self.award_used_recipes(items);
            }
            _ if self.counts_removals(index) => self.check_take_achievements(index, carried),
            _ => {}
        }
    }

    /// `ResultSlot.checkTakeAchievements` 只在 `removeCount > 0` 时 `onCraftedBy`；
    /// `FurnaceResultSlot` 不判，0 也记。两者最后都把 `removeCount` 清零。工作台和玩家 2×2
    /// 的结果容器是 `RecipeCraftingHolder`，中间不论 `removeCount` 都 `awardUsedRecipes`，
    /// 相关物品是整张合成格（还没扣）。
    ///
    /// `ResultSlot.checkTakeAchievements` calls `onCraftedBy` only when `removeCount > 0`;
    /// `FurnaceResultSlot` does not check and awards 0 as well. Both reset `removeCount`.
    /// The crafting table and player 2×2 result container is a `RecipeCraftingHolder`, so
    /// `awardUsedRecipes` runs in between whatever `removeCount` is, with the whole crafting
    /// grid (not yet consumed) as the relevant items.
    fn check_take_achievements(&mut self, index: usize, carried: &ItemStack) {
        let furnace = self.role(index) == Role::Machine;
        if furnace || self.remove_count > 0 {
            let (item, _) = item_and_count(carried);
            self.crafted.push((item, self.remove_count));
        }
        if self.role(index) == Role::CraftResult {
            let cells = self.grid_width() * self.grid_width();
            let grid = self.slots[1..1 + cells].to_vec();
            self.award_used_recipes(grid);
        }
        self.remove_count = 0;
    }

    /// `RecipeCraftingHolder.awardUsedRecipes`：有 `recipeUsed` 就记一次（世界线程随后
    /// `triggerRecipeCrafted`），不是特殊配方的再解锁并把 `recipeUsed` 清空。
    ///
    /// `RecipeCraftingHolder.awardUsedRecipes`: with a `recipeUsed`, record one call (the
    /// world thread then runs `triggerRecipeCrafted`); a non-special recipe is also unlocked
    /// and clears `recipeUsed`.
    fn award_used_recipes(&mut self, items: Vec<ItemStack>) {
        let Some(recipe) = self.recipe_used.as_ref() else {
            return;
        };
        self.used_recipes.push((recipe.clone(), items));
        if !crate::recipe_book::is_special(recipe.get()) {
            self.recipe_used = None;
        }
    }
}

/// 把这次点击记下的 `crafted` 交给玩家，顺序照发生顺序。
///
/// Hand this click's `crafted` awards to the player in the order they happened.
pub(super) fn award(region: &mut Region, id: PlayerId, station: &mut Station) {
    match region.players.get_mut(&id) {
        Some(player) => award_to(player, station),
        None => station.crafted.clear(),
    }
}

/// 玩家 2×2 菜单的版本：调用方已经借着玩家。
///
/// The player 2×2 menu version: the caller already holds the player.
pub(super) fn award_to(player: &mut crate::player::Player, station: &mut Station) {
    for (item, count) in std::mem::take(&mut station.crafted) {
        player
            .item_use_stats
            .award(Stat::new(StatKind::Crafted, item), count);
    }
}

/// 把这次点击的 `awardUsedRecipes` 交给玩家：先 `triggerRecipeCrafted(recipe, items)`，
/// 不是特殊配方的再 `awardRecipes`。
///
/// Hand this click's `awardUsedRecipes` calls to the player: `triggerRecipeCrafted(recipe,
/// items)` first, then `awardRecipes` for a non-special recipe.
pub(super) fn award_used_recipes(
    region: &mut Region,
    id: PlayerId,
    used: Vec<(mc_bamboo_recipes::RecipeHandle, Vec<ItemStack>)>,
) {
    for (recipe, items) in used {
        trigger_recipe_crafted(region, id, recipe.get().id, &items);
        if !crate::recipe_book::is_special(recipe.get()) {
            crate::recipe_book::add_recipes(region, id, [recipe.get()]);
        }
    }
}

/// 官方 `ServerPlayer.triggerRecipeCrafted`：`recipe_crafted` 的载荷是配方 ID 和相关物品，
/// 空格记成 `minecraft:air`（官方 `ItemPredicate` 不会命中空堆）。
///
/// Official `ServerPlayer.triggerRecipeCrafted`: the `recipe_crafted` payload is the recipe
/// id plus the relevant items, with empty slots as `minecraft:air` (no official
/// `ItemPredicate` matches an empty stack).
pub(super) fn trigger_recipe_crafted(
    region: &mut Region,
    id: PlayerId,
    recipe: &str,
    items: &[ItemStack],
) {
    let ingredients: Vec<&str> = items
        .iter()
        .map(|stack| {
            mc_bamboo_data::items::ITEMS
                .get(stack.item as usize)
                .filter(|_| !stack.is_empty())
                .map_or("minecraft:air", |item| item.name)
        })
        .collect();
    crate::advancement_triggers::fire(
        region,
        id,
        "minecraft:recipe_crafted",
        &serde_json::json!({ "recipe_id": recipe, "ingredients": ingredients }),
    );
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::items;
    use mc_bamboo_protocol::packet::play::ContainerInput;

    use super::super::Kind;
    use super::*;

    fn crafting_with_logs(count: i32) -> Station {
        let mut station = Station::create(Kind::Crafting, 1, BlockPos::new(0, 0, 0));
        station.set_by_player(1, ItemStack::new(items::OAK_LOG, count));
        station
    }

    /// 左键取结果：`remove(count)` 加 4，`onTake` 记 4 个木板。
    ///
    /// A left click on the result: `remove(count)` adds 4 and `onTake` awards 4 planks.
    #[test]
    fn taking_the_result_counts_the_whole_stack() {
        let mut station = crafting_with_logs(1);
        station.click(0, 0, ContainerInput::Pickup);
        assert_eq!(station.crafted, vec![(items::OAK_PLANKS, 4)]);
        assert_eq!(station.remove_count, 0);
    }

    /// 右键请求一半（`(4 + 1) / 2 = 2`）：结果容器照样给整堆，`removeCount` 却只加 2。
    ///
    /// A right click requests half (`(4 + 1) / 2 = 2`): the result container still hands
    /// over the whole stack, yet `removeCount` only gains 2.
    #[test]
    fn a_right_click_counts_the_requested_half() {
        let mut station = crafting_with_logs(1);
        station.click(0, 1, ContainerInput::Pickup);
        assert_eq!(station.carried.count, 4);
        assert_eq!(station.crafted, vec![(items::OAK_PLANKS, 2)]);
    }

    /// Shift 连续合成：每一轮 `onQuickCraft` 记一次 4 个，随后的 `onTake` 因为
    /// `removeCount` 已清零什么都不记。
    ///
    /// Shift crafting repeats: each round's `onQuickCraft` awards 4, and the following
    /// `onTake` awards nothing because `removeCount` was already reset.
    #[test]
    fn shift_crafting_counts_each_round_once() {
        let mut station = crafting_with_logs(2);
        station.click(0, 0, ContainerInput::QuickMove);
        assert_eq!(
            station.crafted,
            vec![(items::OAK_PLANKS, 4), (items::OAK_PLANKS, 4)]
        );
    }

    /// 数字键交换：`onSwapCraft(4)` 再 `onTake`。
    ///
    /// A number-key swap: `onSwapCraft(4)` and then `onTake`.
    #[test]
    fn a_hotbar_swap_counts_the_stack() {
        let mut station = crafting_with_logs(1);
        station.click(0, 3, ContainerInput::Swap);
        assert_eq!(station.crafted, vec![(items::OAK_PLANKS, 4)]);
    }

    /// 熔炉结果格不判 `removeCount > 0`：Shift 取出后 `onTake` 再记一个 0。
    ///
    /// The furnace result does not check `removeCount > 0`: after a shift take, `onTake`
    /// awards another 0.
    #[test]
    fn a_furnace_shift_take_also_awards_zero() {
        let mut station = Station::create(Kind::Furnace, 1, BlockPos::new(0, 0, 0));
        station.slots[2] = ItemStack::new(items::IRON_INGOT, 3);
        station.click(2, 0, ContainerInput::QuickMove);
        assert_eq!(
            station.crafted,
            vec![(items::IRON_INGOT, 3), (items::AIR, 0)]
        );
    }

    /// 工作台取结果：`checkTakeAchievements` 记一次 `awardUsedRecipes`，相关物品是取之前的
    /// 整张合成格；普通配方随后清空 `recipeUsed`，合成格扣完后又因为还能合成被重新设上。
    ///
    /// A crafting take: `checkTakeAchievements` records one `awardUsedRecipes` with the
    /// whole grid before consumption; an ordinary recipe then clears `recipeUsed`, which the
    /// consumed grid sets again because it still matches.
    #[test]
    fn a_crafting_take_awards_the_used_recipe_with_the_grid() {
        let mut station = crafting_with_logs(2);
        station.click(0, 0, ContainerInput::Pickup);
        assert_eq!(station.used_recipes.len(), 1);
        let (recipe, grid) = &station.used_recipes[0];
        assert_eq!(recipe.get().id, "minecraft:oak_planks");
        assert_eq!(grid.len(), 9);
        assert_eq!(grid[0], ItemStack::new(items::OAK_LOG, 2));
        assert!(grid[1..].iter().all(ItemStack::is_empty));
        assert_eq!(
            station.recipe_used.as_ref().map(|recipe| recipe.get().id),
            Some("minecraft:oak_planks")
        );
    }

    /// Shift 连续合成两轮：每轮 `onQuickCraft` 和随后的 `onTake` 各调一次
    /// `checkTakeAchievements`，普通配方第二次时 `recipeUsed` 已经清空，所以每轮只记一次。
    ///
    /// Two rounds of shift crafting: each round calls `checkTakeAchievements` from
    /// `onQuickCraft` and again from `onTake`; for an ordinary recipe `recipeUsed` is already
    /// clear the second time, so each round records once.
    #[test]
    fn shift_crafting_awards_once_per_round() {
        let mut station = crafting_with_logs(2);
        station.click(0, 0, ContainerInput::QuickMove);
        let ids: Vec<_> = station
            .used_recipes
            .iter()
            .map(|(recipe, grid)| (recipe.get().id, grid[0].count))
            .collect();
        assert_eq!(
            ids,
            vec![("minecraft:oak_planks", 2), ("minecraft:oak_planks", 1)]
        );
    }

    /// 切石机左键取结果：`carried.onCraftedBy(player, carried.getCount())`。
    ///
    /// A stonecutter left click: `carried.onCraftedBy(player, carried.getCount())`.
    #[test]
    fn a_stonecutter_take_counts_the_carried_stack() {
        let mut station = Station::create(Kind::Stonecutter, 1, BlockPos::new(0, 0, 0));
        station.slots[1] = ItemStack::new(items::STONE_SLAB, 2);
        station.click(1, 0, ContainerInput::Pickup);
        assert_eq!(station.crafted, vec![(items::STONE_SLAB, 2)]);
        // 结果格是直接塞进去的，没有走 `setupResultSlot`，所以 `recipeUsed` 是空的。
        // The result was put in directly without `setupResultSlot`, so `recipeUsed` is empty.
        assert!(station.used_recipes.is_empty());
    }
}
