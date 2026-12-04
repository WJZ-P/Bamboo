//! 配方查找和匹配，对应官方的 `net.minecraft.world.item.crafting`。
//!
//! 只依赖 `mc-bamboo-data` 里导出的配方表，不碰网络和世界线程。物品组件通过
//! `mc-bamboo-protocol` 的补丁解码读取，需要读组件的特殊配方见
//! [`RecipeKind`](mc_bamboo_data::RecipeKind) 各个变体的说明。
//!
//! 查找语义和官方 `RecipeManager.getRecipeFor` 一致：先用提示的配方，
//! 再按注册表顺序取第一条匹配的；输入为空时一个都不找。

mod assemble;
mod display;
mod input;
mod load;
mod manager;
pub use load::{RecipeFile, RecipeRegistry};
mod matching;
mod placement;
mod source;
mod stacked;
mod workstations;

pub use assemble::{assemble, potion_id, remaining_items};
pub use display::{DisplayEntry, RecipeDisplays, display_count};
pub use input::{
    BrewingInput, CraftingContext, CraftingInput, ItemStack, MapScaleLookup, NoMapLookup,
    PositionedCraftInput, RecipeInput, SmithingInput,
};
pub use manager::RecipeManager;
pub use placement::{Placement, grid_walk, placement};
pub use source::{FuelNumbers, FuelStation, RecipeHandle, RecipeProperty, RecipeSource};
pub use stacked::StackedContents;
pub use workstations::{
    accepts_stonecutter_input, brewing_fuel, brewing_inputs, brewing_reagents, built_in_fuel_float,
    built_in_fuel_int, cooking_fuel, crafting_remainder, equipment_slot, equipment_slot_for_item,
    is_brewing_fuel, is_brewing_potion_input, is_brewing_reagent, is_cooking_fuel,
    is_cooking_input, is_equippable_in_slot, is_smithing_addition, is_smithing_base,
    is_smithing_template, item_tag_contains, max_stack_size, same_item_same_components,
    stonecutter_recipes,
};

/// 官方 `Recipe.isSpecial()`：动态合成（烟花、旗帜复制、修复……）和酿造不进配方书。
///
/// Official `Recipe.isSpecial()`: dynamic crafting (fireworks, banner copying, repair, ...)
/// and brewing never enter the recipe book.
pub fn is_special(recipe: &mc_bamboo_data::Recipe) -> bool {
    !recipe.kind.is_learnable()
}
