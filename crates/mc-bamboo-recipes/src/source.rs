//! 固定内置表或由当前世界持有的一代配方。
//! The fixed core tables or a generation of recipes owned by a world.

use crate::{RecipeDisplays, RecipeManager, RecipeRegistry};
use std::{fmt, sync::Arc};

/// 查询配方及其派生显示时使用同一代。
/// A handle to the matching and display tables of one generation.
#[derive(Clone, Default)]
pub struct RecipeSource(Option<Arc<RecipeRegistry>>);

impl RecipeSource {
    /// 绑定到一代编译好的配方。
    /// Use a compiled recipe generation.
    pub fn new(registry: Arc<RecipeRegistry>) -> Self {
        Self(Some(registry))
    }

    /// 本代的配方索引。
    /// The recipe indices in this generation.
    pub fn manager(&self) -> &RecipeManager<'_> {
        match &self.0 {
            Some(r) => r.manager(),
            None => RecipeManager::global(),
        }
    }

    /// 本代的客户端显示与同步数据。
    /// Client displays and synchronization data for this generation.
    pub fn displays(&self) -> &RecipeDisplays {
        match &self.0 {
            Some(r) => r.displays(),
            None => RecipeDisplays::global(),
        }
    }
}

impl PartialEq for RecipeSource {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}

impl fmt::Debug for RecipeSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("RecipeSource")
            .field(&self.0.as_ref().map(Arc::as_ptr))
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
        Some(RecipeHandle(match &self.0 {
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
        match &self.0 {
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
        match &self.0 {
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
