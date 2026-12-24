//! 排给主控的命令选中了谁（岛上的函数和命令方块，见 `command::run_queued`）。
//!
//! 多岛时岛先在自己的快照上把命令试做一遍，主控到这一刻末尾才在权威副本上重做。那时再选一次会
//! 选错人：后面的命令可能已经去掉了标签，借来的别的岛的玩家也会混进 `@e`。所以能选到非玩家实体
//! 的选择器，试做时选中了谁就记下来，重做时照用。只选玩家的不记：主控那时借着全服的玩家，重选才
//! 选得到别的岛上的人。
//!
//! 计分板和队伍命令还记下选中的实体（`@s` 也算）的 UUID：掉落物、标记这类实体一杀就从表里消失，
//! 同一个函数先拿它的分数累加、再把它清掉时，主控落地那会儿它已经不在了，照样要按这个名字算。
//! 它自己的分数由排在后面的那条清理一起清掉（`GlobalEffect::RemoveEntityScores`）。
//!
//! Whom a command queued for the master selected (functions and command blocks on an island,
//! see `command::run_queued`). With several islands the island first tries the command on its
//! own snapshot, and the master redoes it on the authoritative copy at the end of the tick.
//! Selecting again then finds the wrong ones: later commands may have taken the tag away, and
//! players lent from other islands would get into `@e`. So a selector that can find non-player
//! entities remembers whom it found in the trial, and the redo uses that. A players-only
//! selector is not remembered: the master has every player of the server by then, and only
//! selecting again finds those of the other islands.
//!
//! Scoreboard and team commands also remember the UUIDs of the entities selected, `@s` included:
//! items, markers and the like leave the table the moment they are killed, so when one function
//! adds up their scores and then clears them they are gone by the time the master lands the
//! writes, and still have to count under that name. Their own scores go with the cleanup queued
//! after them (`GlobalEffect::RemoveEntityScores`).

use std::{cell::RefCell, sync::Arc};

use mc_bamboo_blocks::entity::EntityUid;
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
pub(crate) struct Picked {
    own: Option<Arc<[Option<Vec<Target>>]>>,
    holders: Holders,
}

/// 非玩家实体和它的 UUID，也就是它的计分板名字。
/// A non-player entity and its UUID, which is its scoreboard name.
type Holder = (EntityUid, [u8; 16]);

/// 用作计分板持有者的实体。`execute as @e` 的每个分支只有 `@s` 一个，就地存着。
/// Entities used as score holders. Each branch of `execute as @e` has only `@s`, kept in place.
#[derive(Debug, Clone, Default)]
enum Holders {
    #[default]
    None,
    One(Holder),
    /// 按实体号升序。 / By ascending entity id.
    Many(Arc<[Holder]>),
}

impl Holders {
    fn new(mut found: Vec<Holder>) -> Self {
        found.sort_unstable();
        match *found {
            [] => Self::None,
            [one] => Self::One(one),
            _ => Self::Many(found.into()),
        }
    }

    fn uuid_of(&self, uid: EntityUid) -> Option<[u8; 16]> {
        let all = match self {
            Self::None => &[],
            Self::One(one) => std::slice::from_ref(one),
            Self::Many(all) => all,
        };
        let at = all.binary_search_by_key(&uid, |&(known, _)| known).ok()?;
        Some(all[at].1)
    }
}

enum Memory {
    Idle,
    Writing {
        picked: Vec<Option<Vec<Target>>>,
        missing: bool,
        holders: Vec<Holder>,
    },
    Reading {
        picked: Picked,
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
        self.own.is_none()
    }

    fn mobs_only(&self) -> bool {
        self.own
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
            Self { own: None, ..self }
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
        holders: Vec::new(),
    });
    let out = f();
    let Memory::Writing {
        picked,
        missing,
        holders,
    } = MEMORY.replace(outer)
    else {
        return (out, Picked::default(), false);
    };
    let any = picked.iter().any(Option::is_some);
    let picked = Picked {
        own: any.then(|| picked.into()),
        holders: Holders::new(holders),
    };
    (out, picked, missing)
}

/// 重做 `f`，选择器照用记下的目标；已经不在这里的去掉，除非它是计分板的持有者（见模块说明）。
///
/// Redo `f` with the remembered targets, leaving out those no longer here unless they are score
/// holders (see the module docs).
pub(crate) fn recall<T>(picked: &Picked, f: impl FnOnce() -> T) -> T {
    if picked.own.is_none() && matches!(picked.holders, Holders::None) {
        return f();
    }
    let outer = MEMORY.replace(Memory::Reading {
        picked: picked.clone(),
        next: 0,
    });
    let out = f();
    MEMORY.set(outer);
    out
}

/// 解一个选择器：平时就是 `find`，试做时顺手记下，重做时照用。`find` 里面再用到的选择器（谓词里
/// 的文本）不单独算。`executor` 是 `@s` 指的那个实体。
///
/// Resolve one selector: normally just `find`, noted down during a trial and reused in the redo.
/// `executor` is the entity behind `@s`.
/// Selectors used inside `find` (text in a predicate) are not counted on their own.
pub(super) fn resolve(
    world: &impl Dims,
    selector: &EntitySelector,
    executor: Option<Target>,
    find: impl FnOnce() -> Result<Vec<Target>, CommandFail>,
) -> Result<Vec<Target>, CommandFail> {
    if MEMORY.with_borrow(|memory| matches!(memory, Memory::Idle)) {
        return find();
    }
    let mut memory = MEMORY.replace(Memory::Idle);
    let found = match &mut memory {
        Memory::Idle => find(),
        Memory::Writing {
            picked, missing, ..
        } => {
            let found = find();
            let targets = found.as_deref().unwrap_or_default();
            let own = picks_own(selector);
            *missing |= !own && !selector.current_entity && targets.is_empty();
            picked.push(own.then(|| targets.to_vec()));
            found
        }
        Memory::Reading { picked, next } => {
            let own = picked.own.as_deref().unwrap_or_default();
            let known = own.get(*next).and_then(Option::as_ref);
            *next += 1;
            let counts = |target: Target| matches!(target, Target::World(uid) if picked.holders.uuid_of(uid).is_some());
            match known {
                Some(known) => Ok(known
                    .iter()
                    .copied()
                    .filter(|&target| holds(world.holder(target), target) || counts(target))
                    .collect()),
                None if selector.current_entity => match executor {
                    Some(gone) if counts(gone) && !holds(world.holder(gone), gone) => {
                        Ok(vec![gone])
                    }
                    _ => find(),
                },
                None => find(),
            }
        }
    };
    MEMORY.set(memory);
    found
}

/// 一个目标的计分板名字：试做时记下实体的 UUID，重做时实体已经不在了就按记下的算。
///
/// The scoreboard name of a target: a trial notes the entity's UUID, and the redo falls back on
/// it once the entity is gone.
pub(crate) fn holder_name(world: &impl Dims, target: Target) -> Option<String> {
    let region = world.holder(target);
    let Target::World(uid) = target else {
        return crate::scoreboard::holder_names(region, &[target]).pop();
    };
    let seen = region.entities.public_at(uid).map(|public| public.uuid);
    let uuid = MEMORY.with_borrow_mut(|memory| match memory {
        Memory::Idle => seen,
        Memory::Writing { holders, .. } => {
            holders.extend(seen.map(|uuid| (uid, uuid)));
            seen
        }
        Memory::Reading { picked, .. } => seen.or_else(|| picked.holders.uuid_of(uid)),
    })?;
    Some(uuid::Uuid::from_bytes(uuid).to_string())
}
