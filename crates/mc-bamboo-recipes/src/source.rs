//! 固定内置表或由当前世界持有的一代配方。
//! The fixed core tables or a generation of recipes owned by a world.

use crate::{RecipeDisplays, RecipeManager, RecipeRegistry};
use std::{fmt, sync::Arc};

/// 查询配方及其派生显示时使用同一代。
/// A handle to the matching and display tables of one generation.
#[derive(Clone, Default)]
pub struct RecipeSource {
    registry: Option<Arc<RecipeRegistry>>,
    brewing_tag: Option<Arc<[i32]>>,
    fuel_numbers: Option<Arc<dyn FuelNumbers>>,
}

/// 用燃料的是哪种工作站：`cooking_fuel` / `brewing_fuel` 里按名字引用的数值在官方是带着
/// 这个方块的掉落上下文求值的（`BaseContainerBlockEntity.getLootContext`）。
///
/// The workstation burning a fuel: official evaluates the numbers `cooking_fuel` /
/// `brewing_fuel` refer to by name in a loot context of this block
/// (`BaseContainerBlockEntity.getLootContext`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FuelStation {
    Furnace,
    BlastFurnace,
    Smoker,
    BrewingStand,
}

impl FuelStation {
    /// 官方内置的 `minecraft:block/fast_cooking` 谓词：高炉和烟熏炉。
    ///
    /// The built-in `minecraft:block/fast_cooking` predicate: blast furnaces and smokers.
    pub fn fast_cooking(self) -> bool {
        matches!(self, Self::BlastFurnace | Self::Smoker)
    }
}

/// 一代里 `context_int_provider` / `context_float_provider` 两张表的求值。只有数据包动过
/// 战利品族或标签的那些代才带；没带时用 [`crate::workstations`] 里写死的内置数值。
///
/// Evaluation of the `context_int_provider` / `context_float_provider` registries of one
/// generation. Only generations whose packs touch the loot family or the tags carry one;
/// without it the built-in numbers hard-coded in [`crate::workstations`] apply.
pub trait FuelNumbers: Send + Sync {
    /// 按名字求一个整数；没有这个名字、或者求不出来是 `None`（调用方用缺省值）。
    ///
    /// An int by name; `None` when the name is missing or cannot be evaluated (the caller
    /// falls back to its default).
    fn int(&self, key: &str, station: FuelStation) -> Option<i32>;

    /// 按名字求一个浮点数，约定同 [`FuelNumbers::int`]。
    ///
    /// A float by name, with the conventions of [`FuelNumbers::int`].
    fn float(&self, key: &str, station: FuelStation) -> Option<f32>;
}

fn core_brewing_tag() -> &'static [i32] {
    use mc_bamboo_data::tags::{TAG_GROUPS, item_tags};
    TAG_GROUPS[item_tags::GROUP].tags[item_tags::BREWING_POTION_INPUTS.index].ids
}

impl RecipeSource {
    /// 绑定到一代编译好的配方。
    /// Use a compiled recipe generation.
    pub fn new(registry: Arc<RecipeRegistry>) -> Self {
        Self {
            registry: Some(registry),
            ..Self::CORE
        }
    }

    /// 与本世界药水槽位判定相关的标签。
    /// Bind the item tags used to accept brewing inputs in this world.
    pub fn with_tags(mut self, tags: &mc_bamboo_data::tag_snapshot::TagSnapshot) -> Self {
        if !tags.core_group("minecraft:item") {
            let bound = tags
                .find("minecraft:item", "minecraft:brewing_potion_inputs")
                .unwrap_or_default();
            if bound != core_brewing_tag() {
                self.brewing_tag = Some(bound.into());
            }
        }
        self
    }

    /// 这一代的燃料数值按 `numbers` 求值（见 [`FuelNumbers`]）。
    ///
    /// Evaluate fuel numbers of this generation through `numbers` (see [`FuelNumbers`]).
    pub fn with_fuel_numbers(mut self, numbers: Option<Arc<dyn FuelNumbers>>) -> Self {
        self.fuel_numbers = numbers;
        self
    }

    /// 这一代自己的燃料数值求值；没有就是内置数值。
    ///
    /// This generation's own fuel number evaluation; the built-in numbers when absent.
    pub fn fuel_numbers(&self) -> Option<&Arc<dyn FuelNumbers>> {
        self.fuel_numbers.as_ref()
    }

    /// 无自定义配方、药水槽位标签或燃料数值。
    /// Core recipe, brewing input and fuel number bindings.
    pub fn is_core(&self) -> bool {
        self.registry.is_none() && self.brewing_tag.is_none() && self.fuel_numbers.is_none()
    }

    /// 内置配方和标签的固定句柄。
    /// The fixed core recipe and tag handle.
    pub const CORE: Self = Self {
        registry: None,
        brewing_tag: None,
        fuel_numbers: None,
    };

    /// 本代的配方索引。
    /// The recipe indices in this generation.
    pub fn manager(&self) -> &RecipeManager<'_> {
        match &self.registry {
            Some(r) => r.manager(),
            None => RecipeManager::global(),
        }
    }

    /// 本代的客户端显示与同步数据。
    /// Client displays and synchronization data for this generation.
    pub fn displays(&self) -> &RecipeDisplays {
        match &self.registry {
            Some(r) => r.displays(),
            None => RecipeDisplays::global(),
        }
    }
}

impl PartialEq for RecipeSource {
    fn eq(&self, other: &Self) -> bool {
        if self.brewing_tag != other.brewing_tag {
            return false;
        }
        match (&self.fuel_numbers, &other.fuel_numbers) {
            (Some(a), Some(b)) if Arc::ptr_eq(a, b) => {}
            (None, None) => {}
            _ => return false,
        }
        match (&self.registry, &other.registry) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl fmt::Debug for RecipeSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("RecipeSource")
            .field(&self.registry.as_ref().map(Arc::as_ptr))
            .finish()
    }
}

/// 菜单或机器缓存的一条配方。缓存仍在使用时保留所属代。
/// A recipe kept by a menu or machine retains its owning generation.
#[derive(Clone)]
pub struct RecipeHandle(StoredRecipe);

#[derive(Clone)]
enum StoredRecipe {
    Core(&'static mc_bamboo_data::Recipe<'static>),
    Loaded(Arc<RecipeRegistry>, usize),
}

impl RecipeHandle {
    /// 最初匹配的定义，换代后仍可结算已经展示的产物。
    /// The original match, including for a result displayed before a reload.
    pub fn get(&self) -> &mc_bamboo_data::Recipe<'_> {
        match &self.0 {
            StoredRecipe::Core(recipe) => recipe,
            StoredRecipe::Loaded(registry, index) => &registry.manager().all()[*index],
        }
    }

    /// 用于存档和奖励的键。
    /// The key used by saves and rewards.
    pub fn key(&self) -> std::borrow::Cow<'static, str> {
        match &self.0 {
            StoredRecipe::Core(recipe) => recipe.id.into(),
            StoredRecipe::Loaded(_, _) => self.get().id.to_owned().into(),
        }
    }
}

impl fmt::Debug for RecipeHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("RecipeHandle").field(&self.get().id).finish()
    }
}

impl RecipeSource {
    /// 按名字取得能跨代持有的定义。
    /// Resolve a name to a definition that can outlive a reload.
    pub fn by_key(&self, name: &str) -> Option<RecipeHandle> {
        Some(RecipeHandle(match &self.registry {
            None => StoredRecipe::Core(RecipeManager::global().recipe(name)?),
            Some(r) => StoredRecipe::Loaded(r.clone(), r.manager().index(name)?),
        }))
    }

    /// 上次匹配来自旧代时，先用它的名字查本代。
    /// Rebind a match hint by name if it came from an older generation.
    pub fn find<I: crate::RecipeInput>(
        &self,
        kind: mc_bamboo_data::RecipeType,
        input: &I,
        hint: Option<&RecipeHandle>,
    ) -> Option<RecipeHandle> {
        match &self.registry {
            None => {
                let manager = RecipeManager::global();
                let hint = hint.and_then(|h| match &h.0 {
                    StoredRecipe::Core(recipe) => Some(*recipe),
                    StoredRecipe::Loaded(_, _) => manager.recipe(h.get().id),
                });
                manager
                    .get_recipe_for(kind, input, hint)
                    .map(|r| RecipeHandle(StoredRecipe::Core(r)))
            }
            Some(r) => {
                let manager = r.manager();
                let hint = hint.and_then(|h| match &h.0 {
                    StoredRecipe::Loaded(owner, i) if Arc::ptr_eq(owner, r) => {
                        manager.all().get(*i)
                    }
                    _ => manager.recipe(h.get().id),
                });
                let found = manager.get_recipe_for(kind, input, hint)?;
                Some(RecipeHandle(StoredRecipe::Loaded(
                    r.clone(),
                    manager.index_of(found)?,
                )))
            }
        }
    }

    /// 指定输入下的切石配方。打开的菜单持有上次选择时的列表。
    /// Stonecutting recipes for an input. Open menus retain their last input selection.
    pub fn stonecutting(&self, item: i32) -> Vec<RecipeHandle> {
        match &self.registry {
            None => crate::stonecutter_recipes(item)
                .map(|r| RecipeHandle(StoredRecipe::Core(r)))
                .collect(),
            Some(r) => r
                .manager()
                .recipes_of(mc_bamboo_data::RecipeType::Stonecutting)
                .filter_map(|v| {
                    if let mc_bamboo_data::RecipeKind::Stonecutting { ingredient, .. } = v.kind
                        && ingredient.test(item)
                    {
                        Some(RecipeHandle(StoredRecipe::Loaded(
                            r.clone(),
                            r.manager().index_of(v)?,
                        )))
                    } else {
                        None
                    }
                })
                .collect(),
        }
    }
}

/// 工作站检验的物品属性集，编号为派生表中的槽位。
/// The ingredient property sets checked by workstation slots.
#[derive(Clone, Copy)]
pub enum RecipeProperty {
    SmithingAddition,
    SmithingBase,
    SmithingTemplate,
    Furnace,
    BlastFurnace,
    Smoker,
    Campfire,
    BrewingInput,
    BrewingReagent,
    Stonecutter,
}

impl RecipeSource {
    /// 与本代发给客户端的对应属性集使用相同成员。
    /// Test membership in the corresponding property set sent to clients.
    pub fn accepts(&self, property: RecipeProperty, item: i32) -> bool {
        use RecipeProperty::*;
        use mc_bamboo_data::CookingKind;
        if let Some(registry) = &self.registry {
            let displays = registry.displays();
            let items = match property {
                Stonecutter => &displays.stone_inputs,
                _ => &displays.properties[property as usize],
            };
            return items.binary_search(&item).is_ok();
        }
        match property {
            SmithingAddition => crate::is_smithing_addition(item),
            SmithingBase => crate::is_smithing_base(item),
            SmithingTemplate => crate::is_smithing_template(item),
            Furnace => crate::is_cooking_input(CookingKind::Smelting, item),
            BlastFurnace => crate::is_cooking_input(CookingKind::Blasting, item),
            Smoker => crate::is_cooking_input(CookingKind::Smoking, item),
            Campfire => crate::is_cooking_input(CookingKind::Campfire, item),
            BrewingInput => crate::brewing_inputs().binary_search(&item).is_ok(),
            BrewingReagent => crate::is_brewing_reagent(item),
            Stonecutter => crate::accepts_stonecutter_input(item),
        }
    }

    /// 酿造输入也接受 brewing_potion_inputs 里的物品。
    /// Brewing input slots also accept members of brewing_potion_inputs.
    pub fn brewing_input(&self, item: i32) -> bool {
        if self.accepts(RecipeProperty::BrewingInput, item) {
            return true;
        }
        self.brewing_tag_contains(item)
    }

    /// brewing_potion_inputs 的成员随世界的标签换代。
    /// The brewing_potion_inputs tag follows the world's current bindings.
    pub fn brewing_tag_contains(&self, item: i32) -> bool {
        let members = self
            .brewing_tag
            .as_deref()
            .unwrap_or_else(|| core_brewing_tag());
        members.contains(&item)
    }
}

impl From<mc_bamboo_data::CookingKind> for RecipeProperty {
    fn from(value: mc_bamboo_data::CookingKind) -> Self {
        use mc_bamboo_data::CookingKind;
        match value {
            CookingKind::Smelting => Self::Furnace,
            CookingKind::Blasting => Self::BlastFurnace,
            CookingKind::Smoking => Self::Smoker,
            CookingKind::Campfire => Self::Campfire,
        }
    }
}
