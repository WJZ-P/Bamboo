//! 数据包加到「解析命令时就要查」的注册表里的名字（现在只有战利品谓词）。
//!
//! 官方 `ResourceOrIdArgument` 在解析命令时就按名字查注册表，查不到报
//! `argument.resource_or_id.no_such_element`。内置数据里没有谓词，名字全来自数据包：生效的
//! 那一份是进程里的一份，`/reload` 换代时整份换掉；加载线程编译新一代函数时，新一代的名字
//! 还没生效，所以用线程局部的「待生效」那一份（官方也是先装好可重载注册表再编译函数）。
//!
//! Names data packs add to registries the command parser checks (only loot predicates
//! for now). Official `ResourceOrIdArgument` looks names up while parsing and reports
//! `argument.resource_or_id.no_such_element` for a missing one. The built-in data holds
//! no predicates, so every name comes from a data pack: the set in effect is one per
//! process and a `/reload` swaps it whole; while the loader thread compiles the next
//! generation's functions those names are not in effect yet, so a thread-local pending
//! set is used instead (the official server also loads the reloadable registries before
//! it compiles functions).

use std::{
    cell::RefCell,
    collections::BTreeSet,
    sync::{Arc, RwLock},
};

/// 一组谓词名（`命名空间:路径`）。
///
/// A set of predicate names (`namespace:path`).
pub type Names = Arc<BTreeSet<String>>;

static ACTIVE: RwLock<Option<Names>> = RwLock::new(None);

thread_local! {
    static PENDING: RefCell<Option<Names>> = const { RefCell::new(None) };
}

/// 换上生效的谓词名（`None` 是没有）。
///
/// Put a set of predicate names in effect (`None` for none).
pub fn install_predicates(names: Option<Names>) {
    *ACTIVE
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = names;
}

/// 在这个线程上把 `names` 当成生效的谓词名跑 `f`（加载线程编译新一代函数时）。
///
/// Run `f` on this thread with `names` taken as the predicate names in effect (while the
/// loader thread compiles the next generation's functions).
pub fn with_pending_predicates<T>(names: Option<Names>, f: impl FnOnce() -> T) -> T {
    let before = PENDING.with(|cell| cell.replace(names));
    let result = f();
    PENDING.with(|cell| *cell.borrow_mut() = before);
    result
}

/// 有没有这个名字的谓词。
///
/// Whether a predicate of this name exists.
pub fn has_predicate(name: &str) -> bool {
    if let Some(found) =
        PENDING.with(|cell| cell.borrow().as_ref().map(|names| names.contains(name)))
    {
        return found;
    }
    ACTIVE
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .is_some_and(|names| names.contains(name))
}
