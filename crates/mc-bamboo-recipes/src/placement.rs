//! 配方的摆放信息：官方 `PlacementInfo` 和 `PlaceRecipeHelper.placeRecipe` 的格子走法。
//!
//! The placement information of a recipe: official `PlacementInfo` and the grid walk of
//! `PlaceRecipeHelper.placeRecipe`.

use mc_bamboo_data::{Ingredient, Recipe, RecipeKind};

/// 官方 `PlacementInfo`：要摆的原料，以及每个格子对应第几个原料（-1 是空格）。
///
/// Official `PlacementInfo`: the ingredients to place and, per grid cell, which ingredient
/// goes there (-1 is an empty cell).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Placement<'a> {
    pub ingredients: Vec<Ingredient<'a>>,
    pub slots: Vec<i32>,
}

impl<'a> Placement<'a> {
    /// 官方 `PlacementInfo.NOT_PLACEABLE`。
    const NOT_PLACEABLE: Self = Self {
        ingredients: Vec::new(),
        slots: Vec::new(),
    };

    /// 官方 `PlacementInfo.create(List<Ingredient>)`：有一个空原料就放不下。
    ///
    /// Official `PlacementInfo.create(List<Ingredient>)`: one empty ingredient makes it
    /// impossible to place.
    fn create(ingredients: Vec<Ingredient<'a>>) -> Self {
        if ingredients.iter().any(Ingredient::is_empty) {
            return Self::NOT_PLACEABLE;
        }
        let slots = (0..ingredients.len() as i32).collect();
        Self { ingredients, slots }
    }

    /// 官方 `PlacementInfo.createFromOptionals`：空格记 -1，不占原料下标。
    ///
    /// Official `PlacementInfo.createFromOptionals`: empty cells are -1 and take no
    /// ingredient index.
    fn from_optionals(cells: &[Option<Ingredient<'a>>]) -> Self {
        let mut ingredients = Vec::with_capacity(cells.len());
        let mut slots = Vec::with_capacity(cells.len());
        for cell in cells {
            match cell {
                Some(ingredient) if ingredient.is_empty() => return Self::NOT_PLACEABLE,
                Some(ingredient) => {
                    slots.push(ingredients.len() as i32);
                    ingredients.push(*ingredient);
                }
                None => slots.push(-1),
            }
        }
        Self { ingredients, slots }
    }

    /// 官方 `PlacementInfo.isImpossibleToPlace`。
    pub fn is_impossible_to_place(&self) -> bool {
        self.slots.is_empty()
    }
}

/// 官方各配方的 `placementInfo()`。特殊配方和酿造是 `NOT_PLACEABLE`。
///
/// Each recipe's official `placementInfo()`. Special recipes and brewing are
/// `NOT_PLACEABLE`.
pub fn placement<'a>(recipe: &Recipe<'a>) -> Placement<'a> {
    match recipe.kind {
        RecipeKind::Shaped { pattern, .. } => Placement::from_optionals(pattern),
        RecipeKind::Shapeless { ingredients, .. } => Placement::create(ingredients.to_vec()),
        RecipeKind::Transmute {
            input,
            material,
            max_material,
            ..
        } => {
            let count = usize::try_from(max_material).unwrap_or(0);
            let mut ingredients = Vec::with_capacity(1 + count);
            ingredients.push(input);
            ingredients.extend(std::iter::repeat_n(material, count));
            Placement::create(ingredients)
        }
        RecipeKind::Dye { target, dye, .. } => Placement::create(vec![target, dye]),
        RecipeKind::Imbue {
            source, material, ..
        } => {
            let mut ingredients = vec![material; 9];
            ingredients[4] = source;
            Placement::create(ingredients)
        }
        RecipeKind::Cooking { ingredient, .. } | RecipeKind::Stonecutting { ingredient, .. } => {
            Placement::create(vec![ingredient])
        }
        RecipeKind::SmithingTransform {
            template,
            base,
            addition,
            ..
        } => Placement::from_optionals(&[template, Some(base), addition]),
        RecipeKind::SmithingTrim {
            template,
            base,
            addition,
            ..
        } => Placement::create(vec![template, base, addition]),
        RecipeKind::Brewing { .. }
        | RecipeKind::FireworkRocket { .. }
        | RecipeKind::FireworkStar { .. }
        | RecipeKind::FireworkStarFade { .. }
        | RecipeKind::MapExtending { .. }
        | RecipeKind::BannerDuplicate { .. }
        | RecipeKind::BookCloning { .. }
        | RecipeKind::ShieldDecoration { .. }
        | RecipeKind::RepairItem
        | RecipeKind::DecoratedPot { .. } => Placement::NOT_PLACEABLE,
    }
}

/// 官方 `PlaceRecipeHelper.placeRecipe`：把 `entries` 依次放进格子，返回 `(条目, 格子下标)`。
/// 有形状的配方按自己的宽高、比格子窄一半以上时居中；别的配方按格子的宽高从左上铺。
///
/// Official `PlaceRecipeHelper.placeRecipe`: walk `entries` into the grid and return
/// `(entry, grid index)` pairs. Shaped recipes use their own size and are centred when
/// less than half as wide (or tall) as the grid; others fill from the top left.
pub fn grid_walk<T: Copy>(
    grid_width: i32,
    grid_height: i32,
    recipe: &Recipe,
    entries: &[T],
) -> Vec<(T, usize)> {
    let (recipe_width, recipe_height) = match recipe.kind {
        RecipeKind::Shaped { width, height, .. } => (i32::from(width), i32::from(height)),
        _ => (grid_width, grid_height),
    };
    let mut entries = entries.iter().copied();
    let mut placed = Vec::new();
    let mut grid_index = 0;
    let mut y = 0;
    while y < grid_height {
        let center_rows = (recipe_height as f32) < grid_height as f32 / 2.0;
        let start_row = (grid_height as f32 / 2.0 - recipe_height as f32 / 2.0).floor() as i32;
        if center_rows && start_row > y {
            grid_index += grid_width;
            y += 1;
        }
        let mut x = 0;
        while x < grid_width {
            let Some(next) = entries.clone().next() else {
                return placed;
            };
            let center_columns = (recipe_width as f32) < grid_width as f32 / 2.0;
            let start_column = (grid_width as f32 / 2.0 - recipe_width as f32 / 2.0).floor() as i32;
            let mut total_width = recipe_width;
            let mut add = x < recipe_width;
            if center_columns {
                total_width = start_column + recipe_width;
                add = start_column <= x && x < start_column + recipe_width;
            }
            if add {
                entries.next();
                placed.push((next, grid_index as usize));
            } else if total_width == x {
                grid_index += grid_width - x;
                break;
            }
            grid_index += 1;
            x += 1;
        }
        y += 1;
    }
    placed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RecipeManager;

    fn recipe(id: &str) -> &'static Recipe<'static> {
        RecipeManager::global().recipe(id).expect(id)
    }

    #[test]
    fn shaped_placement_skips_empty_cells() {
        // 火把：一列两格，没有空格。
        let torch = placement(recipe("minecraft:torch"));
        assert_eq!(torch.slots, vec![0, 1]);
        // 楼梯 3×3 里有三个空格。
        let stairs = placement(recipe("minecraft:oak_stairs"));
        assert_eq!(stairs.ingredients.len(), 6);
        assert_eq!(stairs.slots.iter().filter(|&&slot| slot == -1).count(), 3);
        assert!(placement(recipe("minecraft:repair_item")).is_impossible_to_place());
    }

    /// 一列两格的火把在 3×3 里居中：中间一列的上两格。
    ///
    /// A torch (one column, two rows) is centred in a 3×3 grid: the middle column's top two.
    #[test]
    fn narrow_shaped_recipes_are_centred() {
        let torch = recipe("minecraft:torch");
        let slots = placement(torch).slots;
        let walked: Vec<usize> = grid_walk(3, 3, torch, &slots)
            .into_iter()
            .map(|(_, index)| index)
            .collect();
        assert_eq!(walked, vec![1, 4]);
        // 2×2 里窄不到一半，不居中：左边一列。
        let walked: Vec<usize> = grid_walk(2, 2, torch, &slots)
            .into_iter()
            .map(|(_, index)| index)
            .collect();
        assert_eq!(walked, vec![0, 2]);
        // 无序配方按格子铺：熔炉一格。
        let iron = recipe("minecraft:iron_ingot_from_smelting_iron_ore");
        let walked = grid_walk(1, 1, iron, &placement(iron).slots);
        assert_eq!(walked, vec![(0, 0)]);
    }
}
