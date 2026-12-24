//! 一条命令动手之前站到哪几个岛上（岛的实施计划 4.5.1）。
//!
//! 主控让全部岛坐着（[`crate::island::Seats`]），命令的动作拿到的「这一份 `Region`」是戴着帽子的
//! 那个岛。只碰玩家的命令在家做。[`STANDS`] 里的命令自己站位：先把目标选完、位置算完（只看，看
//! 得到全部岛），再站到要动手的那个岛上。剩下的命令说不清要碰哪些岛，先把全部岛拼起来，和整个
//! 世界一个岛时完全一样；没有核对过的新命令也归这一种。
//!
//! Which islands a command stands on before it acts (island plan 4.5.1). The master seats every
//! island ([`crate::island::Seats`]) and an action's "one `Region`" is the island wearing the
//! hat. Player-only commands run at home. The commands in [`STANDS`] find their own footing:
//! they finish selecting and working out positions first (looking only, and seeing every
//! island), then stand on the island they act on. The reach of the rest is unknown, so every
//! island is joined first, exactly as in a one-island world; new commands nobody has checked
//! belong here too.

use mc_bamboo_command::ParsedCommand;

use crate::command::{Action, CommandWorld, class};

/// 自己站位的命令（都是 [`class::CommandScope::World`]）。`execute` 的每一步只看不动或者自己
/// 站，链尾再单独算一次；`function`、`return` 里的每条命令也是。
///
/// The commands that find their own footing (all [`class::CommandScope::World`]). Each step of
/// `execute` only looks or stands by itself and its tail is settled separately, as is every
/// command inside `function` and `return`.
const STANDS: &[&str] = &[
    "execute",
    "function",
    "return",
    "attribute",
    "clone",
    "compute",
    "damage",
    "data",
    "defaultgamemode",
    "effect",
    "enchant",
    "fill",
    "fillbiome",
    "gamemode",
    "give",
    "item",
    "kill",
    "loot",
    "ride",
    "rotate",
    "setblock",
    "summon",
    "swing",
    "tag",
    "teleport",
    "tp",
];

/// 执行 `parsed` 之前站好位置。
///
/// Find the footing for `parsed` before it runs.
pub(super) fn settle(world: &mut CommandWorld<'_>, parsed: &ParsedCommand, action: Option<Action>) {
    if !world.is_seated() {
        return;
    }
    if matches!(action, Some(Action::Plugin(_) | Action::PluginTree(..))) {
        return plugin(world, action);
    }
    let root = parsed.input.trim_start_matches('/');
    let root = root.split_whitespace().next().unwrap_or("");
    match class::scope_of(root) {
        class::CommandScope::Players => world.go_home(),
        class::CommandScope::World if STANDS.contains(&root) => {}
        class::CommandScope::World => world.join_everything(),
    }
}

/// 插件的命令：声明要看整个世界的把全部岛拼起来，别的在家执行，来源是哪个岛上的实体都一样：
/// 回调只看得到、动得了发起人自己的岛（`IslandPlugins::owner`）。经 `execute in` 到了别的维度时
/// 那里没有这个限制，整个维度插件都看得到，也得全拼。
///
/// A plugin's command: one declared to see the whole world joins every island. Any other runs at
/// home whatever island its source entity is on, because the callback can see and touch only the
/// sender's own island (`IslandPlugins::owner`). Once `execute in` has moved it to another
/// dimension that limit is not there, the plugin sees the whole dimension, and that takes every
/// island as well.
fn plugin(world: &mut CommandWorld<'_>, action: Option<Action>) {
    world.go_home();
    let confined = world.plugins.as_ref().is_some_and(|local| {
        let whole = matches!(action, Some(Action::PluginTree(tree, _))
            if local.session.hooks.command_trees()[tree].world);
        local.owner.is_some() && !whole
    });
    if !confined {
        world.join_everything();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_that_find_their_own_footing_are_world_commands() {
        for root in STANDS {
            assert_eq!(
                class::scope_of(root),
                class::CommandScope::World,
                "{root} 只碰玩家，不用自己站位"
            );
        }
    }
}
