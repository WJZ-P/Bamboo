//! `/tag`：官方 `TagCommand` 的 `add` / `remove` / `list`。
//!
//! 标签存在实体身上（玩家 `Player::tags`、生物 `Mob::tags`、别的实体 `Entity::tags`），
//! 顺序保持官方 `HashSet` 的遍历顺序，存档写出来和官方逐个一致。反馈和返回值走官方
//! `CommandResponseTracker`（[`Tracker`]）。
//!
//! `/tag`: official `TagCommand`'s `add` / `remove` / `list`. Tags live on the entity
//! (`Player::tags`, `Mob::tags`, `Entity::tags` for other entities), kept in official
//! `HashSet` iteration order so the save matches vanilla entry by entry. Feedback and
//! the return value follow official `CommandResponseTracker` ([`Tracker`]).

use std::cell::RefCell;

use mc_bamboo_command::{ParsedCommand, Value, argument::matches_sub_str};
use mc_bamboo_protocol::{
    components::java_hash::TagCapacity,
    text::{Component, TranslateArg},
};

use crate::command::{CommandWorld, command_world::Dims};
use crate::{
    command::{
        feedback::{self, CommandFail, fail},
        response::Tracker,
        select::{self, Target},
        source,
    },
    global_port::GlobalPort,
    inbound::PlayerId,
    region::Region,
};

/// 官方 `Entity.addTag` 的上限：已经有 1024 个标签时不再加。
///
/// Official `Entity.addTag`'s limit: no tag is added once there are 1024.
const MAX_TAGS: usize = 1024;

fn targets(
    region: &impl crate::command::command_world::Dims,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<Vec<Target>, CommandFail> {
    let selector = parsed
        .get("targets")
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))?;
    select::targets(region, id, source::level(region, id), selector)
}

fn name(parsed: &ParsedCommand) -> Result<&str, CommandFail> {
    parsed
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| fail("command.failed"))
}

/// 这个目标现在的标签。实体不在这个岛上时是空的。
///
/// The target's current tags; empty when the entity is not on this island.
fn tags_of(region: &Region, target: Target) -> &[String] {
    match target {
        Target::Player(id) => region
            .players
            .get(&id)
            .map_or(&[][..], |player| &player.tags),
        Target::World(uid) => region
            .entities
            .row_of(uid)
            .and_then(|row| region.entities.row_at(row))
            .map_or(&[][..], mc_bamboo_blocks::entity::EntityRow::tags),
    }
}

/// 改一个目标的标签集合。`change` 只在真的会改时才被调用，所以没变的实体行不会被重写。
///
/// Edit one target's tag set. `change` runs only when it will really change something,
/// so an untouched entity row is not rewritten.
fn edit(
    region: &mut Region,
    target: Target,
    change: impl FnOnce(&mut Vec<String>, &mut TagCapacity),
) {
    match target {
        Target::Player(id) => {
            if let Some(player) = region.players.get_mut(&id) {
                change(&mut player.tags, &mut player.tag_capacity);
            }
        }
        Target::World(uid) => {
            region.entities.with_mut(uid, |entity| {
                let mut capacity = entity.tag_capacity;
                change(entity.tags_mut(), &mut capacity);
                entity.tag_capacity = capacity;
            });
        }
    }
}

/// 官方 `Entity.addTag`：已有 1024 个或已经有这个标签时返回假，否则加进集合。新标签按
/// `HashSet` 的遍历顺序插到该在的位置（同一个桶里的按加入先后）。
///
/// Official `Entity.addTag`: false when there are already 1024 tags or the tag is present;
/// otherwise it joins the set, placed where `HashSet` iteration would put it (insertion
/// order within a bucket).
pub(crate) fn would_add(tags: &[String], name: &str) -> bool {
    tags.len() < MAX_TAGS && !tags.iter().any(|tag| tag == name)
}

/// 把 `name` 加进按 `HashSet` 顺序排的标签表；调用方先用 [`would_add`] 判过。
///
/// Add `name` to a tag list kept in `HashSet` order; the caller checked [`would_add`].
pub(crate) fn insert(tags: &mut Vec<String>, capacity: &mut TagCapacity, name: &str) {
    tags.push(name.to_owned());
    capacity.order(tags);
}

fn add_or_remove(
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    adding: bool,
) -> Result<(), CommandFail> {
    let targets = targets(region, id, parsed)?;
    let name = name(parsed)?.to_owned();
    let mut tracker = Tracker::new();
    for target in targets {
        // 标签在目标自己那一份里。
        // The tags live in the target's own share.
        let region = region.region_of(target);
        let current = tags_of(region, target);
        let changed = if adding {
            would_add(current, &name)
        } else {
            current.contains(&name)
        };
        if changed {
            edit(region, target, |tags, capacity| {
                if adding {
                    insert(tags, capacity, &name);
                } else {
                    capacity.observe(tags);
                    tags.retain(|tag| *tag != name);
                }
            });
        }
        tracker.track_bool(target, changed);
    }
    let (failed, single, multiple) = if adding {
        (
            "commands.tag.add.failed",
            "commands.tag.add.success.single",
            "commands.tag.add.success.multiple",
        )
    } else {
        (
            "commands.tag.remove.failed",
            "commands.tag.remove.success.single",
            "commands.tag.remove.success.multiple",
        )
    };
    let message = match tracker.non_zero() {
        (_, 0) => return Err(fail(failed)),
        (Some(&only), _) => {
            let display = source::display_name(region, only).unwrap_or_else(|| Component::text(""));
            Component::translate(single, [TranslateArg::from(name.clone()), display.into()])
        }
        (None, count) => {
            Component::translate(multiple, [TranslateArg::from(name.clone()), count.into()])
        }
    };
    feedback::success(region, id, message, true);
    feedback::set_result(tracker.total());
    Ok(())
}

/// `/tag <targets> add <name>`。
pub(crate) fn add(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    add_or_remove(region, id, parsed, true)
}

/// `/tag <targets> remove <name>`。
pub(crate) fn remove(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    add_or_remove(region, id, parsed, false)
}

/// `/tag <targets> list`：官方 `listTags`。所有目标的标签并起来，非零计数按每个目标的标签数，
/// 返回并集的大小；没有标签时（并集为空）发 `list.multiple.empty`，不广播。
///
/// `/tag <targets> list`: official `listTags`. The tags of every target are joined, each
/// target is tracked with its own tag count, and the return value is the size of the
/// union; with no tags (an empty union) it sends `list.multiple.empty`, not broadcast.
pub(crate) fn list(
    _port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let targets = targets(region, id, parsed)?;
    let mut tracker = Tracker::new();
    let mut union: Vec<String> = Vec::new();
    for target in targets {
        let tags = tags_of(region.holder(target), target);
        for tag in tags {
            if !union.contains(tag) {
                union.push(tag.clone());
            }
        }
        tracker.track(target, i32::try_from(tags.len()).unwrap_or(i32::MAX));
    }
    let size = i32::try_from(union.len()).unwrap_or(i32::MAX);
    let display = |target: Target| {
        source::display_name(region, target).unwrap_or_else(|| Component::text(""))
    };
    let message = match (union.is_empty(), tracker.non_zero()) {
        (true, (Some(&only), _)) => {
            Component::translate("commands.tag.list.single.empty", [display(only).into()])
        }
        (true, (None, count)) => {
            Component::translate("commands.tag.list.multiple.empty", [count.into()])
        }
        (false, (Some(&only), _)) => Component::translate(
            "commands.tag.list.single.success",
            [
                display(only).into(),
                size.into(),
                crate::scoreboard::format_green_names(&union).into(),
            ],
        ),
        (false, (None, count)) => Component::translate(
            "commands.tag.list.multiple.success",
            [
                count.into(),
                size.into(),
                crate::scoreboard::format_green_names(&union).into(),
            ],
        ),
    };
    feedback::success(region, id, message, false);
    feedback::set_result(size);
    Ok(())
}

thread_local! {
    /// 一次补全计算期间 `tag <targets> remove` 的候选：选中目标的标签并集。补全函数拿不到
    /// 世界，所以在请求进来时按这一行的选择器先算好。
    ///
    /// Candidates of `tag <targets> remove` during one suggestion computation: the union
    /// of the selected targets' tags. The suggestion function cannot reach the world, so
    /// they are computed from this line's selector when the request arrives.
    static SUGGESTING: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// 在一次补全计算期间准备 `remove` 的候选：这一行是 `tag <选择器> ...` 时按来源解析选择器，
/// 收集目标的标签（官方 `getTags(EntityArgument.getEntities(...))`，解析或选择失败时官方
/// 整个补全抛异常，这里就是没有候选）。
///
/// Prepare the `remove` candidates for one suggestion computation: when the line is
/// `tag <selector> ...`, resolve the selector for the source and collect the targets' tags
/// (official `getTags(EntityArgument.getEntities(...))`; when parsing or selecting fails
/// vanilla's suggestion throws, which here means no candidates).
pub(crate) fn while_suggesting<T>(
    region: &Region,
    id: PlayerId,
    line: &str,
    compute: impl FnOnce() -> T,
) -> T {
    let candidates = line
        .strip_prefix("tag ")
        .and_then(|rest| {
            let mut reader = mc_bamboo_command::StringReader::new(rest);
            let selector =
                mc_bamboo_command::argument::entity::parse_entity(&mut reader, false, false)
                    .ok()?;
            let Value::Entity(selector) = selector else {
                return None;
            };
            let found = select::targets(region, id, source::level(region, id), &selector).ok()?;
            let mut union: Vec<String> = Vec::new();
            for target in found {
                for tag in tags_of(region, target) {
                    if !union.contains(tag) {
                        union.push(tag.clone());
                    }
                }
            }
            Some(union)
        })
        .unwrap_or_default();
    SUGGESTING.with(|cell| *cell.borrow_mut() = candidates);
    let result = compute();
    SUGGESTING.with(|cell| cell.borrow_mut().clear());
    result
}

/// 官方 `remove <name>` 的补全：`SharedSuggestionProvider.suggest(getTags(targets))`。
///
/// The official `remove <name>` suggestions:
/// `SharedSuggestionProvider.suggest(getTags(targets))`.
pub(crate) fn suggest_tags(_arguments: &[(String, Value)], lower: &str, out: &mut Vec<String>) {
    SUGGESTING.with(|cell| {
        for tag in cell.borrow().iter() {
            if matches_sub_str(lower, &tag.to_lowercase()) {
                out.push(tag.clone());
            }
        }
    });
}

#[cfg(test)]
mod tests;
