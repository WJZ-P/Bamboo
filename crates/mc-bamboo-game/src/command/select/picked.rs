//! 排给主控的命令选中了谁（岛上的函数和命令方块，见 `command::run_queued`）。
//!
//! 多岛时岛先在自己的快照上把命令试做一遍，主控到这一刻末尾才在权威副本上重做。那时再选一次会
//! 选错人：后面的命令可能已经去掉了标签，借来的别的岛的玩家也会混进 `@e`。所以能选到非玩家实体
//! 的选择器，试做时选中了谁就记下来，重做时照用。只选玩家的不记：主控那时借着全服的玩家，重选才
//! 选得到别的岛上的人。
//!
//! Whom a command queued for the master selected (functions and command blocks on an island,
//! see `command::run_queued`). With several islands the island first tries the command on its
//! own snapshot, and the master redoes it on the authoritative copy at the end of the tick.
//! Selecting again then finds the wrong ones: later commands may have taken the tag away, and
//! players lent from other islands would get into `@e`. So a selector that can find non-player
//! entities remembers whom it found in the trial, and the redo uses that. A players-only
//! selector is not remembered: the master has every player of the server by then, and only
//! selecting again finds those of the other islands.

use std::{cell::RefCell, sync::Arc};

use mc_bamboo_command::{EntitySelector, ParsedCommand, ScoreHolderSpec, Value};

use super::{Target, may_include_non_players};
use crate::command::{
    command_world::{Dims, holds},
    feedback::CommandFail,
};

/// 一条命令的选择器各选中了谁，按命令问的先后；`None` 的重做时再选。
///
/// Whom each selector of a command found, in the order the command asked; `None` selects again.
#[derive(Debug, Clone, Default)]
pub(crate) struct Picked(Option<Arc<[Option<Vec<Target>>]>>);

enum Memory {
    Idle,
    Writing {
        picked: Vec<Option<Vec<Target>>>,
        missing: bool,
    },
    Reading {
        picked: Arc<[Option<Vec<Target>>]>,
        next: usize,
    },
}

thread_local! {
    static MEMORY: RefCell<Memory> = const { RefCell::new(Memory::Idle) };
}

/// 这个选择器选的是不是岛自己的实体。`@s` 不算，它跟着来源走。
///
/// Whether this selector picks entities of the island itself. Not `@s`, which follows the source.
fn picks_own(selector: &EntitySelector) -> bool {
    may_include_non_players(selector) && !selector.current_entity
}

fn selector_of(value: &Value) -> Option<&EntitySelector> {
    match value {
        Value::Entity(selector) | Value::ScoreHolder(ScoreHolderSpec::Selector(selector)) => {
            Some(selector)
        }
        _ => None,
    }
}

/// 这条命令自己直接选了实体（不经 `/execute` 分叉）：每个岛各选各的，选到的那个岛留下它的结果。
///
/// Whether this command itself selects entities (without an `/execute` fork): each island
/// selects its own, and the island that found some keeps the outcome.
pub(crate) fn picks_entities(parsed: &ParsedCommand) -> bool {
    parsed
        .arguments
        .iter()
        .any(|(_, value)| selector_of(value).is_some_and(picks_own))
}

impl Picked {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_none()
    }

    fn mobs_only(&self) -> bool {
        self.0
            .iter()
            .flat_map(|picked| picked.iter())
            .flatten()
            .flatten()
            .all(|target| matches!(target, Target::World(_)))
    }

    /// 只由一个岛留下的命令（命令方块、按实体分过叉的）：`@e` 里有玩家时别的岛的玩家也该算，
    /// 不记，留给主控重选。
    ///
    /// For a command only one island keeps (a command block, a chain forked over entities): when
    /// `@e` found players those of other islands count too, so forget it and let the master
    /// select again.
    pub(crate) fn unless_players(self) -> Self {
        if self.mobs_only() {
            self
        } else {
            Self::default()
        }
    }

    /// 重做时这个参数不用看别的岛：它选中的都记着，而且没有玩家。
    ///
    /// Whether the redo needs no other island for this argument: all it selected is remembered
    /// and none of it is a player.
    pub(crate) fn settles(&self, value: &Value) -> bool {
        !self.is_empty() && self.mobs_only() && selector_of(value).is_some_and(picks_own)
    }
}

/// 试做 `f` 并记下它的选择器选中了谁。第三个返回值：只选玩家的选择器在这个岛上一个人都没选到，
/// 别的岛上可能有，要主控重选才知道。
///
/// Try `f` and remember whom its selectors found. The third result: a players-only selector
/// found nobody on this island; other islands may have some, which only the master can tell by
/// selecting again.
pub(crate) fn remember<T>(f: impl FnOnce() -> T) -> (T, Picked, bool) {
    let outer = MEMORY.replace(Memory::Writing {
        picked: Vec::new(),
        missing: false,
    });
    let out = f();
    let Memory::Writing { picked, missing } = MEMORY.replace(outer) else {
        return (out, Picked::default(), false);
    };
    let any = picked.iter().any(Option::is_some);
    (out, Picked(any.then(|| picked.into())), missing)
}

/// 重做 `f`，选择器照用记下的目标；已经不在这里的去掉。
///
/// Redo `f` with the remembered targets, leaving out those no longer here.
pub(crate) fn recall<T>(picked: &Picked, f: impl FnOnce() -> T) -> T {
    let Some(picked) = &picked.0 else {
        return f();
    };
    let outer = MEMORY.replace(Memory::Reading {
        picked: Arc::clone(picked),
        next: 0,
    });
    let out = f();
    MEMORY.set(outer);
    out
}

/// 解一个选择器：平时就是 `find`，试做时顺手记下，重做时照用。`find` 里面再用到的选择器（谓词里
/// 的文本）不单独算。
///
/// Resolve one selector: normally just `find`, noted down during a trial and reused in the redo.
/// Selectors used inside `find` (text in a predicate) are not counted on their own.
pub(super) fn resolve(
    world: &impl Dims,
    selector: &EntitySelector,
    find: impl FnOnce() -> Result<Vec<Target>, CommandFail>,
) -> Result<Vec<Target>, CommandFail> {
    if MEMORY.with_borrow(|memory| matches!(memory, Memory::Idle)) {
        return find();
    }
    let mut memory = MEMORY.replace(Memory::Idle);
    let found = match &mut memory {
        Memory::Idle => find(),
        Memory::Writing { picked, missing } => {
            let found = find();
            let targets = found.as_deref().unwrap_or_default();
            let own = picks_own(selector);
            *missing |= !own && !selector.current_entity && targets.is_empty();
            picked.push(own.then(|| targets.to_vec()));
            found
        }
        Memory::Reading { picked, next } => {
            let known = picked.get(*next).and_then(Option::as_ref);
            *next += 1;
            match known {
                Some(known) => Ok(known
                    .iter()
                    .copied()
                    .filter(|&target| holds(world.holder(target), target))
                    .collect()),
                None => find(),
            }
        }
    };
    MEMORY.set(memory);
    found
}
