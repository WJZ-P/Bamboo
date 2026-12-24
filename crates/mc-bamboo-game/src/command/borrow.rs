//! 主控执行一条命令前怎么借岛（岛的实施计划 4.5.1）。
//!
//! 只分两种：只碰玩家和全局状态的命令，借全服的玩家就够（[`Borrow::All`]）；别的命令让全部岛
//! 坐着（[`Borrow::Seats`]），执行到哪一步要哪个岛的地，由 [`super::settle`] 现场决定。解析不了
//! 或者没有权限的一行也归第一种：它只会报错，不能让没有权限的玩家随手让全服等岛。
//!
//! How the master borrows islands before running a command (island plan 4.5.1). Two kinds only:
//! a command that touches just players and global state needs everyone's players
//! ([`Borrow::All`]); any other command gets every island seated ([`Borrow::Seats`]) and
//! [`super::settle`] decides at each step whose ground it needs. A line that does not parse or
//! lacks permission is of the first kind: it only reports an error, and a player without
//! permission must not make the server wait for islands at will.

use std::collections::BTreeSet;

use mc_bamboo_command::{ParsedCommand, ScoreHolderSpec, SelectorFilter, Value};
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::director::RegionId;

use crate::{
    command::{
        class,
        select::{self, picked::Picked},
        source,
    },
    datapack::exec::Bound,
    inbound::PlayerId,
    island::{Borrow, BorrowClass, Islands},
    region::Region,
};

/// 这条命令（开头的 `/` 已经去掉）要怎么借岛（见模块说明）。`into` 是发起人的岛，控制台是家岛。
///
/// How this command, already without its leading `/`, borrows islands (see the module docs).
/// `into` is the sender's island, the home island for the console.
pub(crate) fn plan_borrow(
    islands: &Islands,
    into: RegionId,
    id: PlayerId,
    command: &str,
) -> Borrow {
    if !islands.several() {
        return Borrow::All;
    }
    // `into` 一定停放着（混合驱动下玩家自己的岛不在时请求排队），只查停放着的岛，
    // 免得 `iter()` / `get()` 碰到不在主控手里的槽位。
    // `into` is always parked (a request waits when its own island is away);
    // look only at parked islands so no away slot is dereferenced.
    let Some(home) = islands.parked().find(|island| island.id == into) else {
        return Borrow::World(BorrowClass::Other);
    };
    let level = source::level(&home.region, id);
    if home.region.plugins.is_some()
        && let Some(world) = super::plugin_tree::scope(&home.region, command, id, level)
    {
        return if world {
            Borrow::World(BorrowClass::Other)
        } else {
            Borrow::Islands(BTreeSet::from([into]), BorrowClass::Other)
        };
    }
    let graph = super::player_graph(&home.region, id, level);
    if !crate::command::may_use_root(&graph, command, level) {
        return Borrow::All;
    }
    // 被插件占了短名的原版命令按它本来的名字归类。
    // A vanilla command whose short name a plugin took is classed under its own name.
    let own_name = graph.canonical(command);
    let players_only = class::scope_of(own_name) == class::CommandScope::Players;
    // 大多数只碰玩家的命令连选择器都没有，不用先解析一遍。
    // Most player-only commands name no selector at all and need no parse here.
    if players_only && !command.contains(['@', '"', '\'', '-']) {
        return Borrow::All;
    }
    // 和执行时解析得一样：数据包自己的谓词、战利品表要认得，`run` 后面可能是插件的命令，要用这名
    // 玩家的整棵树。认不得就成了写错的一行，执行时只看得到发起人的岛。
    // Parse as execution will: names the data packs define must be known, and a plugin command may
    // follow `run`, which takes this player's whole tree. An unknown one would count as a mistyped
    // line and then run seeing the sender's island only.
    let parsed = (home.region.global.data).with_parser(|| graph.parse(command, level));
    let Ok(parsed) = parsed else {
        return Borrow::All;
    };
    if players_only && !looks_around(&parsed) {
        return Borrow::All;
    }
    let root = own_name.split_whitespace().next().unwrap_or("");
    Borrow::Seats(class_of(root))
}

/// 只碰玩家的命令里有没有要看实体或者方块的参数：能选到非玩家实体的选择器（`scoreboard
/// players set @e`、`team join`、`say`），会现场求值的文本（`selector`、`nbt`、`score`）。
///
/// Whether a player-only command has an argument that looks at entities or blocks: a selector
/// that may pick non-players (`scoreboard players set @e`, `team join`, `say`) or text resolved
/// on the spot (`selector`, `nbt`, `score`).
pub(super) fn looks_around(parsed: &ParsedCommand) -> bool {
    parsed.arguments.iter().any(|(_, value)| match value {
        Value::Entity(selector) | Value::ScoreHolder(ScoreHolderSpec::Selector(selector)) => {
            select::may_include_non_players(selector)
        }
        // 写 UUID 也是在找那只实体，反馈里要它的名字。
        // A typed UUID looks the entity up too, and feedback shows its name.
        Value::ScoreHolder(ScoreHolderSpec::Text(name)) => uuid::Uuid::parse_str(name).is_ok(),
        Value::Message(message) => message
            .parts
            .iter()
            .any(|part| select::may_include_non_players(&part.selector)),
        Value::Component(text) => resolves(text),
        _ => false,
    })
}

/// 这段文本里有没有要现场求值的部分。 / Whether any part of this text is resolved on the spot.
fn resolves(text: &Tag) -> bool {
    match text {
        Tag::Compound(fields) => fields.iter().any(|(key, value)| {
            matches!(key.as_str(), "selector" | "nbt" | "score") || resolves(value)
        }),
        Tag::List(items) => items.iter().any(resolves),
        _ => false,
    }
}

/// 函数（或 `/execute` 链）排给主控的这条命令落地时不用看别的岛上的玩家：来源静默（没有
/// 反馈要发给 OP），只写计分板的分数、队伍成员、命令存储或者计划事件队列，持有者和实体参数
/// 只有写出来的名字、`*`、岛上已经选好的实体（`picked`）和 `@s`，而且 `@s` 是这个岛上的人。
/// 改分数和队伍要通知客户端，广播编好的帧就够。名单之外的一律返回假。
///
/// Whether landing this command, queued for the master by a function (or an `/execute`
/// chain), never looks at players of other islands: a silent source (no feedback for ops), a
/// write to scores, team members, command storage or the schedule only, holder and entity
/// arguments that are typed names, `*`, entities the island has already selected (`picked`) or
/// `@s`, and an `@s` that is on this island. Score and team changes notify clients by
/// broadcasting encoded frames. Anything not listed returns false.
pub(crate) fn stays_on_island(
    region: &Region,
    bound: &Bound,
    parsed: &ParsedCommand,
    picked: &Picked,
) -> bool {
    if !parsed.chain.is_empty() || !source_stays(region, bound) {
        return false;
    }
    let words = super::data::literal_words(parsed);
    let mut words = words.iter().map(String::as_str);
    let listed = match (words.next(), words.next(), words.next()) {
        (
            Some("scoreboard"),
            Some("players"),
            Some("set" | "add" | "remove" | "reset" | "enable" | "operation" | "get"),
        ) => true,
        // 换队的是玩家时定位栏要重连，得看得到他。
        // A player changing teams reconnects on the locator bar and must be in sight.
        (Some("team"), Some("join" | "leave"), _) => !picked.is_empty(),
        // `compute` 求值的数字提供器可以带任意条件。
        // The number provider of `compute` may carry any condition.
        (Some("data"), ..) => super::data::targets_storage(parsed) && words.all(|w| w != "compute"),
        (Some("schedule"), ..) => true,
        _ => false,
    };
    listed
        && parsed
            .arguments
            .iter()
            .all(|(_, value)| picked.settles(value) || value_stays(region, bound, value))
}

/// [`stays_on_island`] 的 `/execute store` 版：写回分数或者命令存储。
///
/// [`stays_on_island`] for an `/execute store` write-back to a score or command storage.
pub(crate) fn store_stays_on_island(
    region: &Region,
    bound: &Bound,
    parsed: &ParsedCommand,
    step: u32,
    picked: &Picked,
) -> bool {
    let Some(step) = parsed.chain.get(step as usize) else {
        return false;
    };
    let layer = |kind: &str| super::execute::has_literal(parsed, kind, step.level);
    source_stays(region, bound)
        && (layer("score") || layer("storage"))
        && step
            .arguments
            .iter()
            .all(|(_, value)| picked.settles(value) || value_stays(region, bound, value))
}

fn source_stays(region: &Region, bound: &Bound) -> bool {
    bound.silent && !bound.traced && bound.source.dim.is_none_or(|dim| dim == region.dim)
}

fn value_stays(region: &Region, bound: &Bound, value: &Value) -> bool {
    let selector = match value {
        Value::Entity(selector) => selector,
        Value::ScoreHolder(ScoreHolderSpec::Selector(selector)) => selector,
        Value::Component(_) | Value::Message(_) => return false,
        _ => return true,
    };
    // 选择器的权限看来源；`@s` 换了岛就要去别的岛上找他。条件里只有 `predicate` 能看到
    // 他以外的东西。
    // A selector's permission comes from the source, and an `@s` who changed islands must be
    // looked up there. Among the filters only `predicate` can see anything beyond him.
    let here = |id: PlayerId| region.players.contains_key(&id);
    selector.current_entity
        && !selector
            .filters
            .iter()
            .any(|filter| matches!(filter, SelectorFilter::Predicate(..)))
        && (bound.permission.is_some() || super::console::is_console(bound.id) || here(bound.id))
        && match bound.source.entity {
            Some(source::Entity::Player(id)) => here(id),
            Some(source::Entity::World(_)) | None => true,
        }
}

/// 剖析样本按顶层字面量归类（`/execute` 不论链尾是什么都算一类）。
///
/// Profiler sample class by root literal (`/execute` is one class whatever
/// its tail).
fn class_of(root: &str) -> BorrowClass {
    match root {
        "gamemode" => BorrowClass::Gamemode,
        "kill" | "damage" => BorrowClass::Hurt,
        "effect" => BorrowClass::Effect,
        "execute" => BorrowClass::Execute,
        _ => BorrowClass::Other,
    }
}
