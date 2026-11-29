//! 按名字缓存的解析结果（战利品表、交易、物品修饰器）。
//!
//! 解析时 `#标签` 引用当场展开成那一代标签的条目，所以标签换代（`/reload` 改了标签）以后
//! 整份缓存作废：读的时候发现代数变了就清空。解析在锁外做，写回时代数又变了就不写，免得
//! 把旧标签下的结果留进新一代。
//!
//! Parse results cached by name (loot tables, trades, item modifiers). Parsing expands
//! `#tag` references against the tags of that generation, so the whole cache is void
//! once the tags change (a `/reload` that changes tags): a read that sees a new
//! generation clears it. Parsing happens outside the lock and a write-back is skipped
//! when the generation moved again meanwhile, so a result under old tags never stays
//! in the new generation.

use std::{collections::HashMap, sync::Mutex};

use mc_bamboo_data::active_generation;

pub(crate) struct NameCache<V> {
    inner: Mutex<(u64, Option<HashMap<String, V>>)>,
}

impl<V: Clone> NameCache<V> {
    pub(crate) const fn new() -> Self {
        Self {
            inner: Mutex::new((0, None)),
        }
    }

    /// 现在这一代标签下缓存着的值。
    ///
    /// The value cached under the tags in effect.
    pub(crate) fn get(&self, name: &str) -> Option<V> {
        let generation = active_generation();
        let mut inner = self.lock();
        if inner.0 != generation {
            *inner = (generation, None);
            return None;
        }
        inner.1.as_ref()?.get(name).cloned()
    }

    /// 记下 `generation` 这一代标签下解析出的值；代数已经变了就不记。
    ///
    /// Record a value parsed under tag generation `generation`; skipped when the
    /// generation has moved on.
    pub(crate) fn insert(&self, generation: u64, name: &str, value: V) {
        let mut inner = self.lock();
        if active_generation() != generation {
            return;
        }
        if inner.0 != generation {
            *inner = (generation, None);
        }
        inner
            .1
            .get_or_insert_with(HashMap::new)
            .insert(name.to_owned(), value);
    }

    /// 全部清掉（覆盖层换代时）。
    ///
    /// Drop everything (when the overlay changes).
    pub(crate) fn clear(&self) {
        self.lock().1 = None;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, (u64, Option<HashMap<String, V>>)> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}
