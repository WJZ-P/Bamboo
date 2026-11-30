//! 玩家的配方书：官方 `ServerRecipeBook` 的已知配方和待高亮配方，存进玩家存档的 `recipeBook`。
//!
//! `/recipe`、进度奖励（`AdvancementRewards.grant` → `awardRecipesByKey`）往里加，实体谓词的
//! `recipes` 从这里读。解锁新配方时照官方触发 `recipe_unlocked`。配方书的网络包
//! （`recipe_book_add` / `recipe_book_remove` / `recipe_book_settings`）还没做：客户端的配方书
//! 界面不会跟着变，见 README。
//!
//! The player's recipe book: the known and highlighted recipes of official
//! `ServerRecipeBook`, saved as `recipeBook` in the player data. `/recipe` and advancement
//! rewards (`AdvancementRewards.grant` → `awardRecipesByKey`) add to it, and the `recipes`
//! entity predicate reads it. Unlocking a recipe fires `recipe_unlocked` as vanilla does.
//! The recipe book packets (`recipe_book_add` / `recipe_book_remove` /
//! `recipe_book_settings`) are not implemented yet, so the client's recipe book screen does
//! not follow; see the README.

use std::collections::BTreeSet;

use mc_bamboo_data::{Recipe, RecipeKind, recipes::RECIPES};
use mc_bamboo_nbt::Tag;

use crate::{inbound::PlayerId, region::Region};

/// 一名玩家的配方书。`settings` 是 `RecipeBookSettings` 的那几个开关，原样带着。
///
/// One player's recipe book. `settings` are the `RecipeBookSettings` flags, carried as is.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RecipeBook {
    known: BTreeSet<String>,
    highlight: BTreeSet<String>,
    settings: Vec<(String, Tag)>,
}

/// 官方 `Recipe.isSpecial()`：动态合成（烟花、旗帜复制、修复……）和酿造不进配方书。
///
/// Official `Recipe.isSpecial()`: dynamic crafting (fireworks, banner copying, repair, ...)
/// and brewing never enter the recipe book.
pub(crate) fn is_special(recipe: &Recipe) -> bool {
    !recipe.kind.is_learnable()
}

/// 官方 `RecipeManager.listDisplaysForRecipe` 给这个配方的显示条目数：特殊配方没有，
/// `TransmuteRecipe` 每个材料数一条，别的一条。
///
/// How many display entries official `RecipeManager.listDisplaysForRecipe` gives this
/// recipe: none for special recipes, one per material count for `TransmuteRecipe`, one
/// otherwise.
pub(crate) fn display_count(recipe: &Recipe) -> i32 {
    if is_special(recipe) {
        return 0;
    }
    match recipe.kind {
        RecipeKind::Transmute {
            min_material,
            max_material,
            ..
        } => (max_material - min_material + 1).max(0),
        _ => 1,
    }
}

/// 按 ID 找配方（官方 `RecipeManager.byKey`）。
///
/// Find a recipe by id (official `RecipeManager.byKey`).
pub(crate) fn recipe(id: &str) -> Option<&'static Recipe> {
    RECIPES.iter().find(|recipe| recipe.id == id)
}

/// 官方 `RecipeManager.getLearnableRecipes()`：全部非特殊配方。
///
/// Official `RecipeManager.getLearnableRecipes()`: every non-special recipe.
pub(crate) fn learnable() -> impl Iterator<Item = &'static Recipe> {
    RECIPES.iter().filter(|recipe| !is_special(recipe))
}

impl RecipeBook {
    /// 官方 `ServerRecipeBook.contains`。
    ///
    /// Official `ServerRecipeBook.contains`.
    pub(crate) fn contains(&self, id: &str) -> bool {
        self.known.contains(id)
    }

    /// 读 `recipeBook`：官方 `loadUntrusted` 只留配方表里还有的 ID。
    ///
    /// Read `recipeBook`: official `loadUntrusted` keeps only ids still in the recipe table.
    pub(crate) fn from_tag(tag: Option<&Tag>) -> Self {
        let mut book = Self::default();
        let Some(Tag::Compound(entries)) = tag else {
            return book;
        };
        let ids = |value: &Tag| -> Vec<String> {
            match value {
                Tag::List(items) => items
                    .iter()
                    .filter_map(|item| match item {
                        Tag::String(id) if recipe(id).is_some() => Some(id.clone()),
                        _ => None,
                    })
                    .collect(),
                _ => Vec::new(),
            }
        };
        for (key, value) in entries {
            match key.as_str() {
                "recipes" => book.known.extend(ids(value)),
                "toBeDisplayed" => book.highlight.extend(ids(value)),
                _ => book.settings.push((key.clone(), value.clone())),
            }
        }
        book
    }

    /// 官方 `ServerRecipeBook.pack()` 经 `Packed.CODEC` 写出的 `recipeBook`：两份列表加上
    /// 读进来的开关。
    ///
    /// The `recipeBook` official `ServerRecipeBook.pack()` writes through `Packed.CODEC`: the
    /// two lists plus the flags read in.
    pub(crate) fn to_tag(&self) -> Tag {
        let list =
            |set: &BTreeSet<String>| Tag::List(set.iter().cloned().map(Tag::String).collect());
        let mut entries = vec![
            ("recipes".to_owned(), list(&self.known)),
            ("toBeDisplayed".to_owned(), list(&self.highlight)),
        ];
        entries.extend(self.settings.iter().cloned());
        Tag::Compound(entries)
    }
}

/// 官方 `ServerRecipeBook.addRecipes`：没学过的非特殊配方记成已知并高亮，触发一次
/// `recipe_unlocked`。返回这些配方的显示条目数（官方 `recipe_book_add` 包的条目数）。
///
/// Official `ServerRecipeBook.addRecipes`: each unknown non-special recipe becomes known
/// and highlighted and fires `recipe_unlocked` once. Returns the display entry count of
/// those recipes (the entry count of the official `recipe_book_add` packet).
pub(crate) fn add_recipes<'a>(
    region: &mut Region,
    id: PlayerId,
    recipes: impl IntoIterator<Item = &'a Recipe>,
) -> i32 {
    let mut displays = 0;
    for recipe in recipes {
        let Some(player) = region.players.get_mut(&id) else {
            return displays;
        };
        if player.recipe_book.known.contains(recipe.id) || is_special(recipe) {
            continue;
        }
        player.recipe_book.known.insert(recipe.id.to_owned());
        player.recipe_book.highlight.insert(recipe.id.to_owned());
        displays += display_count(recipe);
        crate::advancement_triggers::fire(
            region,
            id,
            "minecraft:recipe_unlocked",
            &serde_json::json!({ "recipe": recipe.id }),
        );
    }
    displays
}

/// 官方 `ServerRecipeBook.removeRecipes`：已知的配方忘掉（连同高亮）。返回它们的显示条目数。
///
/// Official `ServerRecipeBook.removeRecipes`: known recipes are forgotten (with their
/// highlight). Returns their display entry count.
pub(crate) fn remove_recipes<'a>(
    region: &mut Region,
    id: PlayerId,
    recipes: impl IntoIterator<Item = &'a Recipe>,
) -> i32 {
    let Some(player) = region.players.get_mut(&id) else {
        return 0;
    };
    let mut displays = 0;
    for recipe in recipes {
        if player.recipe_book.known.remove(recipe.id) {
            player.recipe_book.highlight.remove(recipe.id);
            displays += display_count(recipe);
        }
    }
    displays
}

/// 官方 `ServerPlayer.awardRecipesByKey`：按 ID 找到配方再 `addRecipes`，找不到的跳过。
///
/// Official `ServerPlayer.awardRecipesByKey`: find each recipe by id and `addRecipes`;
/// unknown ids are skipped.
pub(crate) fn award_by_key(region: &mut Region, id: PlayerId, keys: &[String]) {
    let recipes: Vec<&'static Recipe> = keys.iter().filter_map(|key| recipe(key)).collect();
    add_recipes(region, id, recipes);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 官方 26.3 实测：`RecipeManager` 2042 个配方里可学的 1739 个，显示条目共 1746 个
    /// （`map_cloning` 一个配方 8 条）。
    ///
    /// Measured on official 26.3: 1739 of the 2042 `RecipeManager` recipes are learnable and
    /// they have 1746 display entries (`map_cloning` alone has 8).
    #[test]
    fn learnable_recipes_and_display_counts_match_the_official_manager() {
        assert_eq!(RECIPES.len(), 2042);
        assert_eq!(learnable().count(), 1739);
        assert_eq!(learnable().map(display_count).sum::<i32>(), 1746);
        assert_eq!(recipe("minecraft:map_cloning").map(display_count), Some(8));
        assert_eq!(recipe("minecraft:repair_item").map(display_count), Some(0));
    }

    #[test]
    fn the_saved_book_drops_unknown_recipes_and_keeps_the_flags() {
        let tag = Tag::Compound(vec![
            (
                "recipes".to_owned(),
                Tag::List(vec![
                    Tag::String("minecraft:crafting_table".to_owned()),
                    Tag::String("bamboo:gone".to_owned()),
                ]),
            ),
            ("toBeDisplayed".to_owned(), Tag::List(Vec::new())),
            ("isGuiOpen".to_owned(), Tag::Byte(1)),
        ]);
        let book = RecipeBook::from_tag(Some(&tag));
        assert!(book.contains("minecraft:crafting_table"));
        assert!(!book.contains("bamboo:gone"));
        assert_eq!(
            book.to_tag(),
            Tag::Compound(vec![
                (
                    "recipes".to_owned(),
                    Tag::List(vec![Tag::String("minecraft:crafting_table".to_owned())])
                ),
                ("toBeDisplayed".to_owned(), Tag::List(Vec::new())),
                ("isGuiOpen".to_owned(), Tag::Byte(1)),
            ])
        );
        assert_eq!(
            RecipeBook::default().to_tag(),
            Tag::Compound(vec![
                ("recipes".to_owned(), Tag::List(Vec::new())),
                ("toBeDisplayed".to_owned(), Tag::List(Vec::new())),
            ])
        );
    }
}
