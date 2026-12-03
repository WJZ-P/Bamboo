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
