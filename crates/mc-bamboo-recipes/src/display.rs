//! 配方的客户端显示：官方 `RecipeManager.finalizeRecipeLoading` 算出的三样东西，编好网络字节。
//!
//! - 显示条目（`RecipeDisplayEntry`）：遍历全部配方（注册表顺序），每个配方的
//!   `Recipe.display()` 一条一个显示 ID。分组名按第一次出现的先后编号。
//! - 属性集（`RecipePropertySet`）：熔炉类、锻造台、酿造台的槽位过滤用的物品集合。
//! - 切石机表（`SelectableRecipe.SingleInputSet`）：切石机按钮列表。
//!
//! 配方表是编译进来的，这些字节只算一次。`SlotDisplay` / `RecipeDisplay` 的编码照官方各自的
//! `STREAM_CODEC`。属性集在官方是 `Set.copyOf`，迭代顺序每次启动都不一样；这里固定按物品 ID
//! 升序、键按官方 `RECIPE_PROPERTY_SETS` 声明的先后写，客户端读成集合，结果相同。
//!
//! The client-side recipe displays: the three things official
//! `RecipeManager.finalizeRecipeLoading` computes, encoded as network bytes once.
//! Display entries walk every recipe in registry order, one display id per entry of
//! `Recipe.display()`; group names are numbered by first appearance. Property sets and the
//! stonecutter list feed the furnace, smithing, brewing and stonecutter menus. Official
//! property sets are `Set.copyOf` whose order changes every launch; Bamboo writes items in
//! ascending id order and keys in the declaration order of `RECIPE_PROPERTY_SETS`, which
//! the client reads back as the same sets.

use std::{collections::BTreeMap, ops::Range, sync::OnceLock};

use mc_bamboo_data::{
    CookingKind, Ingredient, Recipe, RecipeKind, Stack, items, registries::data_component_type,
};
use mc_bamboo_protocol::codec::{write_bool, write_f32, write_string, write_varint};

use crate::{
    RecipeManager,
    placement::{Placement, placement},
};

/// `minecraft:slot_display` 注册表 ID。
///
/// `minecraft:slot_display` registry ids.
mod slot {
    pub(super) const EMPTY: i32 = 0;
    pub(super) const ANY_FUEL: i32 = 1;
    pub(super) const WITH_ANY_POTION: i32 = 2;
    pub(super) const ONLY_WITH_COMPONENT: i32 = 3;
    pub(super) const ITEM: i32 = 4;
    pub(super) const ITEM_STACK: i32 = 5;
    pub(super) const TAG: i32 = 6;
    pub(super) const DYED: i32 = 7;
    pub(super) const SMITHING_TRIM: i32 = 8;
    pub(super) const COMPOSITE: i32 = 10;
}

/// `minecraft:recipe_display` 注册表 ID。
///
/// `minecraft:recipe_display` registry ids.
mod display_type {
    pub(super) const CRAFTING_SHAPELESS: i32 = 0;
    pub(super) const CRAFTING_SHAPED: i32 = 1;
    pub(super) const FURNACE: i32 = 2;
    pub(super) const STONECUTTER: i32 = 3;
    pub(super) const SMITHING: i32 = 4;
}

/// 官方 `RecipeManager.RECIPE_PROPERTY_SETS` 的键，按声明的先后。
///
/// The keys of official `RecipeManager.RECIPE_PROPERTY_SETS`, in declaration order.
const PROPERTY_SETS: [&str; 9] = [
    "minecraft:smithing_addition",
    "minecraft:smithing_base",
    "minecraft:smithing_template",
    "minecraft:furnace_input",
    "minecraft:blast_furnace_input",
    "minecraft:smoker_input",
    "minecraft:campfire_input",
    "minecraft:brewing_input",
    "minecraft:brewing_reagent",
];

/// 一个显示条目：它属于哪个配方，以及编好的字节。
///
/// One display entry: the recipe it belongs to and its encoded bytes.
#[derive(Debug, Clone)]
pub struct DisplayEntry {
    /// 配方在 [`RecipeManager::all`] 里的下标。
    ///
    /// The recipe's index in [`RecipeManager::all`].
    pub recipe: usize,
    /// 整个 `RecipeDisplayEntry.STREAM_CODEC` 的字节。
    ///
    /// The whole `RecipeDisplayEntry.STREAM_CODEC` bytes.
    entry: Box<[u8]>,
    /// 其中 `RecipeDisplay` 那一段，`place_ghost_recipe` 单独发它。
    ///
    /// The `RecipeDisplay` part of it, which `place_ghost_recipe` sends alone.
    display: Range<usize>,
}

impl DisplayEntry {
    /// 官方 `RecipeDisplayEntry.STREAM_CODEC` 的字节。
    ///
    /// The bytes of official `RecipeDisplayEntry.STREAM_CODEC`.
    pub fn entry_bytes(&self) -> &[u8] {
        &self.entry
    }

    /// 官方 `RecipeDisplay.STREAM_CODEC` 的字节。
    ///
    /// The bytes of official `RecipeDisplay.STREAM_CODEC`.
    pub fn display_bytes(&self) -> &[u8] {
        &self.entry[self.display.clone()]
    }
}

/// 全部显示条目和两张同步表，官方 `RecipeManager` 加载完配方之后的那几份派生数据。
///
/// Every display entry plus the two synced tables: the derived data official
/// `RecipeManager` builds after loading recipes.
pub struct RecipeDisplays {
    entries: Vec<DisplayEntry>,
    /// 每个配方的显示 ID 范围，下标和 [`RecipeManager::all`] 一致。
    ///
    /// Each recipe's display id range, indexed like [`RecipeManager::all`].
    by_recipe: Vec<Range<u32>>,
    /// `ClientboundUpdateRecipesPacket` 的包体。
    ///
    /// The body of `ClientboundUpdateRecipesPacket`.
    update_recipes: Vec<u8>,
    pub(crate) properties: [Vec<i32>; 9],
    pub(crate) stone_inputs: Vec<i32>,
}

impl RecipeDisplays {
    /// 全进程共用的一份，第一次用到时编码。
    ///
    /// The process-wide copy, encoded on first use.
    pub fn global() -> &'static Self {
        static GLOBAL: OnceLock<RecipeDisplays> = OnceLock::new();
        GLOBAL.get_or_init(|| Self::build(RecipeManager::global()))
    }

    /// 编译这张配方表的全部显示与工作站同步数据。
    /// Compile all displays and workstation synchronization data for this manager.
    pub fn build(manager: &RecipeManager) -> Self {
        let recipes = manager.all();
        let mut groups: BTreeMap<&str, i32> = BTreeMap::new();
        let mut entries = Vec::new();
        let mut by_recipe = Vec::with_capacity(recipes.len());
        for (index, recipe) in recipes.iter().enumerate() {
            // 官方 `unpackRecipeInfo`：分组名第一次出现时取当时的表长当编号，不管有没有显示。
            // Official `unpackRecipeInfo` numbers a group on first sight, display or not.
            let group = if recipe.group.is_empty() {
                None
            } else {
                let next = groups.len() as i32;
                Some(*groups.entry(recipe.group).or_insert(next))
            };
            let start = entries.len() as u32;
            let requirements = (!crate::is_special(recipe)).then(|| placement(recipe));
            for display in displays_of(recipe) {
                let id = entries.len() as i32;
                let mut entry = Vec::new();
                write_varint(&mut entry, id);
                let display_start = entry.len();
                entry.extend_from_slice(&display);
                let display_end = entry.len();
                // `ByteBufCodecs.OPTIONAL_VAR_INT`：0 是没有，否则是值加一。
                // `ByteBufCodecs.OPTIONAL_VAR_INT`: 0 is absent, otherwise value + 1.
                write_varint(&mut entry, group.map_or(0, |group| group + 1));
                write_varint(&mut entry, recipe.category.id());
                write_requirements(&mut entry, requirements.as_ref());
                entries.push(DisplayEntry {
                    recipe: index,
                    entry: entry.into_boxed_slice(),
                    display: display_start..display_end,
                });
            }
            by_recipe.push(start..entries.len() as u32);
        }
        let (update_recipes, properties, stone_inputs) = update_recipes_body(manager);
        Self {
            entries,
            by_recipe,
            update_recipes,
            properties,
            stone_inputs,
        }
    }

    /// 显示条目一共多少个。
    ///
    /// How many display entries there are.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// 一个也没有（不会发生，配方表编译进来了）。
    ///
    /// Whether there are none (never, the recipe table is compiled in).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 官方 `RecipeManager.getRecipeFromDisplay`：客户端给的显示 ID，越界是 `None`。
    ///
    /// Official `RecipeManager.getRecipeFromDisplay`: a client display id; out of range is
    /// `None`.
    pub fn entry(&self, id: i32) -> Option<&DisplayEntry> {
        usize::try_from(id).ok().and_then(|id| self.entries.get(id))
    }

    /// 官方 `RecipeManager.listDisplaysForRecipe`：这个配方的显示 ID，特殊配方是空的。
    ///
    /// Official `RecipeManager.listDisplaysForRecipe`: this recipe's display ids, empty for
    /// special recipes.
    pub fn ids_of(&self, recipe: usize) -> Range<u32> {
        self.by_recipe.get(recipe).cloned().unwrap_or(0..0)
    }

    /// `ClientboundUpdateRecipesPacket` 的包体（不含包 ID）。
    ///
    /// The body of `ClientboundUpdateRecipesPacket`, without the packet id.
    pub fn update_recipes_body(&self) -> &[u8] {
        &self.update_recipes
    }
}

/// `Optional<List<Ingredient>>`：特殊配方没有，别的是 `placementInfo().ingredients()`。
///
/// `Optional<List<Ingredient>>`: absent for special recipes, otherwise
/// `placementInfo().ingredients()`.
fn write_requirements(out: &mut Vec<u8>, placement: Option<&Placement>) {
    let Some(placement) = placement else {
        write_bool(out, false);
        return;
    };
    write_bool(out, true);
    write_varint(out, placement.ingredients.len() as i32);
    for ingredient in &placement.ingredients {
        write_holder_set(out, ingredient);
    }
}

/// 官方 `ByteBufCodecs.holderSet(ITEM)`：标签写 0 加标签名，直接列表写个数加一再按
/// `HolderSet` 顺序写物品 ID。
///
/// Official `ByteBufCodecs.holderSet(ITEM)`: a tag is 0 plus its name, a direct list is
/// its size plus one followed by the item ids in `HolderSet` order.
pub(crate) fn write_holder_set(out: &mut Vec<u8>, ingredient: &Ingredient) {
    match ingredient.tag {
        Some(tag) => {
            write_varint(out, 0);
            write_string(out, tag);
        }
        None => {
            write_varint(out, ingredient.order.len() as i32 + 1);
            for &item in ingredient.order {
                write_varint(out, item);
            }
        }
    }
}

/// `SlotDisplay.TagSlotDisplay`：官方 `Ingredient.display()` 一律是它。
///
/// `SlotDisplay.TagSlotDisplay`; official `Ingredient.display()` always returns it.
fn tag_slot(out: &mut Vec<u8>, ingredient: &Ingredient) {
    write_varint(out, slot::TAG);
    write_holder_set(out, ingredient);
}

/// 官方 `Ingredient.optionalIngredientToDisplay`：没有原料是 `Empty`。
///
/// Official `Ingredient.optionalIngredientToDisplay`: no ingredient is `Empty`.
fn optional_tag_slot(out: &mut Vec<u8>, ingredient: Option<&Ingredient>) {
    match ingredient {
        Some(ingredient) => tag_slot(out, ingredient),
        None => write_varint(out, slot::EMPTY),
    }
}

/// `SlotDisplay.ItemSlotDisplay`。
fn item_slot(out: &mut Vec<u8>, item: i32) {
    write_varint(out, slot::ITEM);
    write_varint(out, item);
}

/// `SlotDisplay.ItemStackSlotDisplay`：`ItemStackTemplate` 是物品、数量、组件补丁。
///
/// `SlotDisplay.ItemStackSlotDisplay`: an `ItemStackTemplate` is item, count and the
/// component patch.
fn stack_slot(out: &mut Vec<u8>, item: i32, count: i32, components: &[u8]) {
    write_varint(out, slot::ITEM_STACK);
    write_varint(out, item);
    write_varint(out, count);
    out.extend_from_slice(components);
}

fn result_slot(out: &mut Vec<u8>, stack: Stack) {
    stack_slot(out, stack.item, stack.count, stack.components);
}

/// 官方 `AbstractCookingRecipe.furnaceIcon()`。
fn furnace_icon(kind: CookingKind) -> i32 {
    match kind {
        CookingKind::Smelting => items::FURNACE,
        CookingKind::Blasting => items::BLAST_FURNACE,
        CookingKind::Smoking => items::SMOKER,
        CookingKind::Campfire => items::CAMPFIRE,
    }
}

/// `minecraft:trim_pattern` 同步注册表里的 ID。
///
/// The id in the synced `minecraft:trim_pattern` registry.
fn trim_pattern_id(pattern: &str) -> i32 {
    mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|registry| registry.name == "minecraft:trim_pattern")
        .and_then(|registry| registry.entries.iter().position(|entry| *entry == pattern))
        .map_or(0, |id| id as i32)
}

/// 一个配方的 `Recipe.display()`，每条是编好的 `RecipeDisplay.STREAM_CODEC` 字节。
///
/// A recipe's `Recipe.display()`, each entry encoded with `RecipeDisplay.STREAM_CODEC`.
fn displays_of(recipe: &Recipe) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    match recipe.kind {
        RecipeKind::Shaped {
            width,
            height,
            pattern,
            result,
        } => {
            write_varint(&mut out, display_type::CRAFTING_SHAPED);
            write_varint(&mut out, i32::from(width));
            write_varint(&mut out, i32::from(height));
            write_varint(&mut out, pattern.len() as i32);
            for cell in pattern {
                optional_tag_slot(&mut out, cell.as_ref());
            }
            result_slot(&mut out, result);
            item_slot(&mut out, items::CRAFTING_TABLE);
        }
        RecipeKind::Shapeless {
            ingredients,
            result,
        } => {
            write_varint(&mut out, display_type::CRAFTING_SHAPELESS);
            write_varint(&mut out, ingredients.len() as i32);
            for ingredient in ingredients {
                tag_slot(&mut out, ingredient);
            }
            result_slot(&mut out, result);
            item_slot(&mut out, items::CRAFTING_TABLE);
        }
        RecipeKind::Transmute {
            input,
            material,
            min_material,
            max_material,
            result_item,
            result_count,
            result_components,
            add_material_count,
        } => {
            // 官方的循环从 `min` 起每轮只多加一个材料：第 k 条有 k+1 个材料，产物数量按
            // `min + k` 算。
            // The official loop adds one material per round from `min`: entry k has k+1
            // materials and its result size uses `min + k`.
            let mut displays = Vec::new();
            for (round, materials) in (min_material..=max_material).zip(1..) {
                let size = if add_material_count {
                    result_count + round
                } else {
                    result_count
                };
                let mut out = Vec::new();
                write_varint(&mut out, display_type::CRAFTING_SHAPELESS);
                write_varint(&mut out, 1 + materials);
                tag_slot(&mut out, &input);
                for _ in 0..materials {
                    tag_slot(&mut out, &material);
                }
                match result_item {
                    Some(item) => stack_slot(&mut out, item, size, result_components),
                    None => {
                        write_varint(&mut out, slot::COMPOSITE);
                        write_varint(&mut out, input.order.len() as i32);
                        for &item in input.order {
                            stack_slot(&mut out, item, size, result_components);
                        }
                    }
                }
                item_slot(&mut out, items::CRAFTING_TABLE);
                displays.push(out);
            }
            return displays;
        }
        RecipeKind::Dye { target, dye, .. } => {
            let dye_slot = |out: &mut Vec<u8>| {
                write_varint(out, slot::ONLY_WITH_COMPONENT);
                tag_slot(out, &dye);
                write_varint(out, data_component_type::DYE);
            };
            write_varint(&mut out, display_type::CRAFTING_SHAPELESS);
            write_varint(&mut out, 2);
            tag_slot(&mut out, &target);
            dye_slot(&mut out);
            write_varint(&mut out, slot::DYED);
            dye_slot(&mut out);
            tag_slot(&mut out, &target);
            item_slot(&mut out, items::CRAFTING_TABLE);
        }
        RecipeKind::Imbue {
            source,
            material,
            result,
        } => {
            write_varint(&mut out, display_type::CRAFTING_SHAPED);
            write_varint(&mut out, 3);
            write_varint(&mut out, 3);
            write_varint(&mut out, 9);
            for cell in 0..9 {
                if cell == 4 {
                    write_varint(&mut out, slot::WITH_ANY_POTION);
                    tag_slot(&mut out, &source);
                } else {
                    tag_slot(&mut out, &material);
                }
            }
            write_varint(&mut out, slot::WITH_ANY_POTION);
            result_slot(&mut out, result);
            item_slot(&mut out, items::CRAFTING_TABLE);
        }
        RecipeKind::Cooking {
            kind,
            ingredient,
            result,
            experience,
            time,
        } => {
            write_varint(&mut out, display_type::FURNACE);
            tag_slot(&mut out, &ingredient);
            write_varint(&mut out, slot::ANY_FUEL);
            result_slot(&mut out, result);
            item_slot(&mut out, furnace_icon(kind));
            write_varint(&mut out, time);
            write_f32(&mut out, experience);
        }
        RecipeKind::Stonecutting { ingredient, result } => {
            write_varint(&mut out, display_type::STONECUTTER);
            tag_slot(&mut out, &ingredient);
            result_slot(&mut out, result);
            item_slot(&mut out, items::STONECUTTER);
        }
        RecipeKind::SmithingTransform {
            template,
            base,
            addition,
            result,
        } => {
            write_varint(&mut out, display_type::SMITHING);
            optional_tag_slot(&mut out, template.as_ref());
            tag_slot(&mut out, &base);
            optional_tag_slot(&mut out, addition.as_ref());
            result_slot(&mut out, result);
            item_slot(&mut out, items::SMITHING_TABLE);
        }
        RecipeKind::SmithingTrim {
            template,
            base,
            addition,
            pattern,
        } => {
            write_varint(&mut out, display_type::SMITHING);
            tag_slot(&mut out, &template);
            tag_slot(&mut out, &base);
            tag_slot(&mut out, &addition);
            write_varint(&mut out, slot::SMITHING_TRIM);
            tag_slot(&mut out, &base);
            tag_slot(&mut out, &addition);
            // `ByteBufCodecs.holder`：注册表里的引用写 ID 加一。
            // `ByteBufCodecs.holder`: a registry reference is its id plus one.
            write_varint(&mut out, trim_pattern_id(pattern) + 1);
            item_slot(&mut out, items::SMITHING_TABLE);
        }
        // 官方 `Recipe.display()` 的默认实现是空表：特殊配方和酿造没有显示。
        // The default `Recipe.display()` is empty: special recipes and brewing have none.
        RecipeKind::Brewing { .. }
        | RecipeKind::FireworkRocket { .. }
        | RecipeKind::FireworkStar { .. }
        | RecipeKind::FireworkStarFade { .. }
        | RecipeKind::MapExtending { .. }
        | RecipeKind::BannerDuplicate { .. }
        | RecipeKind::BookCloning { .. }
        | RecipeKind::ShieldDecoration { .. }
        | RecipeKind::RepairItem
        | RecipeKind::DecoratedPot { .. } => return Vec::new(),
    }
    vec![out]
}

/// 官方 `RecipeManager.finalizeRecipeLoading` 里每个配方给九个属性集贡献的原料。
///
/// The ingredients each recipe contributes to the nine property sets in official
/// `RecipeManager.finalizeRecipeLoading`.
fn property_ingredients<'a>(recipe: &Recipe<'a>) -> [Option<Ingredient<'a>>; 9] {
    let mut sets: [Option<Ingredient>; 9] = [None; 9];
    match recipe.kind {
        RecipeKind::SmithingTransform {
            template,
            base,
            addition,
            ..
        } => {
            sets[0] = addition;
            sets[1] = Some(base);
            sets[2] = template;
        }
        RecipeKind::SmithingTrim {
            template,
            base,
            addition,
            ..
        } => {
            sets[0] = Some(addition);
            sets[1] = Some(base);
            sets[2] = Some(template);
        }
        RecipeKind::Cooking {
            kind, ingredient, ..
        } => {
            let index = match kind {
                CookingKind::Smelting => 3,
                CookingKind::Blasting => 4,
                CookingKind::Smoking => 5,
                CookingKind::Campfire => 6,
            };
            sets[index] = Some(ingredient);
        }
        RecipeKind::Brewing { input, reagent, .. } => {
            sets[7] = Some(input.item);
            sets[8] = Some(reagent.item);
        }
        _ => {}
    }
    sets
}

/// `ClientboundUpdateRecipesPacket.STREAM_CODEC`：属性集表，然后是切石机表
/// （`SingleInputSet.noRecipeCodec`：原料加结果显示）。官方跳过放不下的非特殊配方。
///
/// `ClientboundUpdateRecipesPacket.STREAM_CODEC`: the property set map, then the
/// stonecutter list (`SingleInputSet.noRecipeCodec`: ingredient plus result display).
/// Official skips non-special recipes that cannot be placed.
fn update_recipes_body(manager: &RecipeManager) -> (Vec<u8>, [Vec<i32>; 9], Vec<i32>) {
    let mut sets: [Vec<i32>; 9] = Default::default();
    let mut stonecutter = Vec::new();
    for recipe in manager.all() {
        if !crate::is_special(recipe) && placement(recipe).is_impossible_to_place() {
            continue;
        }
        for (set, ingredient) in sets.iter_mut().zip(property_ingredients(recipe)) {
            if let Some(ingredient) = ingredient {
                set.extend_from_slice(ingredient.items);
            }
        }
        if let RecipeKind::Stonecutting { ingredient, result } = recipe.kind {
            stonecutter.push((ingredient, result));
        }
    }
    let mut out = Vec::new();
    write_varint(&mut out, PROPERTY_SETS.len() as i32);
    for (key, items) in PROPERTY_SETS.into_iter().zip(&mut sets) {
        items.sort_unstable();
        items.dedup();
        write_string(&mut out, key);
        write_varint(&mut out, items.len() as i32);
        for &item in items.iter() {
            write_varint(&mut out, item);
        }
    }
    write_varint(&mut out, stonecutter.len() as i32);
    let mut stone_inputs = Vec::new();
    for (ingredient, result) in stonecutter {
        stone_inputs.extend_from_slice(ingredient.items);
        write_holder_set(&mut out, &ingredient);
        result_slot(&mut out, result);
    }
    stone_inputs.sort_unstable();
    stone_inputs.dedup();
    (out, sets, stone_inputs)
}

/// 一个配方 `display()` 的条数，官方 `listDisplaysForRecipe` 给出的条目数。
///
/// How many entries a recipe's `display()` has, the count official
/// `listDisplaysForRecipe` gives.
pub fn display_count(recipe: &Recipe) -> usize {
    match recipe.kind {
        RecipeKind::Transmute {
            min_material,
            max_material,
            ..
        } => usize::try_from(max_material - min_material + 1).unwrap_or(0),
        _ if crate::is_special(recipe) => 0,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 官方 26.3 实测：显示条目 1746 个，`map_cloning` 一个配方 8 条。
    ///
    /// Measured on official 26.3: 1746 display entries, eight for `map_cloning` alone.
    #[test]
    fn display_ids_follow_registry_order() {
        let displays = RecipeDisplays::global();
        let manager = RecipeManager::global();
        assert_eq!(displays.len(), 1746);
        let total: usize = manager.all().iter().map(display_count).sum();
        assert_eq!(total, displays.len());
        let index = manager
            .all()
            .iter()
            .position(|recipe| recipe.id == "minecraft:map_cloning")
            .expect("map_cloning");
        assert_eq!(displays.ids_of(index).len(), 8);
        for id in displays.ids_of(index) {
            assert_eq!(
                displays.entry(id as i32).map(|entry| entry.recipe),
                Some(index)
            );
        }
        assert!(displays.entry(-1).is_none());
        assert!(displays.entry(displays.len() as i32).is_none());
    }

    /// 工作台配方的显示条目逐字节写出来核对：有形状的显示、分组、分类、放置原料。
    ///
    /// The crafting table recipe's display entry checked byte for byte.
    #[test]
    fn crafting_table_display_entry_bytes() {
        let manager = RecipeManager::global();
        let index = manager
            .all()
            .iter()
            .position(|recipe| recipe.id == "minecraft:crafting_table")
            .expect("crafting_table");
        let displays = RecipeDisplays::global();
        let id = displays.ids_of(index).start;
        let entry = displays.entry(id as i32).expect("entry");
        let mut expected = Vec::new();
        write_varint(&mut expected, id as i32);
        let prefix = expected.len();
        // 有形状、2×2、四格木板标签、结果一个工作台、站点工作台。
        // Shaped, 2×2, four planks tags, one crafting table result, crafting table station.
        write_varint(&mut expected, 1);
        write_varint(&mut expected, 2);
        write_varint(&mut expected, 2);
        write_varint(&mut expected, 4);
        for _ in 0..4 {
            write_varint(&mut expected, 6);
            write_varint(&mut expected, 0);
            write_string(&mut expected, "minecraft:planks");
        }
        write_varint(&mut expected, 5);
        write_varint(&mut expected, items::CRAFTING_TABLE);
        write_varint(&mut expected, 1);
        expected.extend_from_slice(&[0, 0]);
        write_varint(&mut expected, 4);
        write_varint(&mut expected, items::CRAFTING_TABLE);
        assert_eq!(entry.display_bytes(), &expected[prefix..]);
        // 没有分组、`crafting_misc`、四个木板原料。
        // No group, `crafting_misc`, four planks ingredients.
        write_varint(&mut expected, 0);
        write_varint(&mut expected, 3);
        write_bool(&mut expected, true);
        write_varint(&mut expected, 4);
        for _ in 0..4 {
            write_varint(&mut expected, 0);
            write_string(&mut expected, "minecraft:planks");
        }
        assert_eq!(entry.entry_bytes(), &expected[..]);
    }

    #[test]
    fn update_recipes_lists_every_property_set_and_stonecutter_recipe() {
        let body = RecipeDisplays::global().update_recipes_body();
        assert_eq!(body[0], 9);
        let stonecutter = RecipeManager::global()
            .recipes_of(mc_bamboo_data::RecipeType::Stonecutting)
            .count();
        assert!(stonecutter > 200, "{stonecutter}");
    }
}
