//! 命令的分发、命令树和补全。
//!
//! 解析在 `mc-bamboo-command`。这里按官方把解析结果做成世界状态的改动，
//! 并在进服时把玩家用得了的命令树发给客户端。
//!
//! Command dispatch, the command tree, and suggestions.
//!
//! Parsing lives in `mc-bamboo-command`. This module turns a parsed command into world
//! changes and sends each player the command tree they can use when they join.

pub(crate) use players::{change_own_mode, set_mode};

/// 这名来源用不用得了这条命令（开头的 `/` 已经去掉）的顶层字面量，另见
/// [`borrow::plan_borrow`]。
///
/// Whether this source may use the root literal of this command, already without its leading `/`
/// (see also [`borrow::plan_borrow`]).
pub(crate) fn may_use_root(graph: &CommandGraph, line: &str, level: u8) -> bool {
    let root = line.split_whitespace().next().unwrap_or("");
    graph
        .root_literal(root)
        .is_some_and(|node| graph.can_use(node, level))
}

pub(crate) mod admin;
pub(crate) mod advancement;
#[cfg(feature = "oracle-samples")]
mod advancement_replay;
#[cfg(feature = "oracle-samples")]
pub use advancement_replay::replay_advancement_command;
pub(crate) mod attribute;
mod blocks;
pub(crate) mod borrow;
mod bossbar;
mod catalog;
mod class;
pub(crate) mod clone;
pub(crate) mod command_world;
pub(crate) mod console;
pub(crate) mod damage;
pub(crate) mod data;
pub(crate) mod data_source;
mod datapack;
#[cfg(feature = "oracle-samples")]
mod pack_create_replay;
#[cfg(feature = "oracle-samples")]
pub use pack_create_replay::{
    CreationObservation, TICK_STEP, replay_pack_commands, replay_pack_create,
};
pub(crate) mod datapack_suggestions;
mod dialog;
mod fetchprofile;
mod posteffect;
pub(crate) mod profiling;
pub(crate) mod test;
mod waypoint;
#[cfg(feature = "oracle-samples")]
pub use dialog::replay_dialog_command;
#[cfg(feature = "oracle-samples")]
pub use posteffect::replay_post_effects;
#[cfg(feature = "oracle-samples")]
pub use waypoint::{replay_foreign_waypoint, replay_waypoints};
mod effect;
mod effects;
mod enchant;
mod equip;
pub(crate) mod execute;
mod experience;
pub(crate) mod feedback;
pub(crate) mod fillbiome;
pub(crate) mod forceload;
pub(crate) mod function;
mod gamerule;
#[cfg(feature = "oracle-samples")]
mod give_clear_replay;
#[cfg(feature = "oracle-samples")]
pub use give_clear_replay::replay_give_clear;
mod item;
pub(crate) use item::stack_display_name;
mod items;
mod kill;
mod locate;
pub(crate) mod looking_at;
mod loot;
mod particle;
pub(crate) mod place;
pub(crate) mod players;
mod playsound;
mod plugin_tree;
pub(crate) mod predicate_view;
mod random;
pub(crate) mod rcon_text;
mod recipe;
mod response;
pub(crate) mod ride;
pub(crate) mod rights;
mod rotate;
mod save;
mod scoreboard;
pub(crate) mod select;
mod settle;
pub(crate) mod slots;
pub(crate) mod source;
mod spectate;
pub(crate) mod spread;
mod stopsound;
pub(crate) mod stopwatch;
pub(crate) mod structure_predicate;
pub(crate) mod summon;
mod swing;
pub(crate) mod tag;
mod team;
pub(crate) mod teleport;

pub(crate) use command_world::CommandWorld;
pub(crate) use teleport::{
    PlacedTransition, place_accepted, place_player, place_player_at_respawn, rotation_of,
    send_teleport_entity, snap_player, spectator_teleport, teleport_keeping_rotation,
    teleport_keeping_rotation_into, teleport_player,
};
pub(crate) use world_border::format_fixed as java_fixed;
#[cfg(feature = "oracle-samples")]
pub(crate) mod dims_replay;
mod nbt_visitor;
pub(crate) mod note;
pub(crate) mod text;
pub(crate) mod tick;
#[cfg(feature = "oracle-samples")]
mod tick_replay;
#[cfg(feature = "oracle-samples")]
pub use tick_replay::{replay_tick_commands, replay_tick_world};
pub(crate) mod time;
pub(crate) mod title;
mod trigger;
pub(crate) mod weather;
pub(crate) mod world_border;
#[cfg(feature = "oracle-samples")]
mod worldgen_replay;
#[cfg(feature = "oracle-samples")]
pub use worldgen_replay::replay_worldgen_command;
pub(crate) mod world_settings;

#[cfg(test)]
mod parse_fuzz;
#[cfg(any(test, feature = "oracle-samples"))]
pub(crate) mod test_support;

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, OnceLock},
};

use mc_bamboo_command::{
    ArgumentType, CommandGraph, NodeKind, ParsedCommand, StringKind, permission,
};
use mc_bamboo_protocol::{
    frame::{FrameError, append_frame},
    packet::play::{
        ArgumentNode, ArgumentProperties, CommandNode, CommandNodeKind, CommandSuggestions,
        CommandTree, EntityEvent, PERMISSION_LEVEL_ALL, SignedCommand, StringProperty, Suggestion,
    },
};
use tracing::error;

use crate::{
    chat,
    command::feedback::CommandFail,
    global::Global,
    global_port::{GlobalEffect, GlobalPort},
    inbound::PlayerId,
    outgoing::SharedFrames,
    region::Region,
    secure_chat,
};

/// 全局类命令（岛的实施计划 4.4）的函数：拿权威的 `Global`，只在主控执行。
///
/// A global command's function (island plan 4.4): it takes the authoritative
/// `Global` and runs only on the master.
pub(crate) type CommandFn =
    fn(&mut Global, &mut CommandWorld<'_>, PlayerId, &ParsedCommand) -> Result<(), CommandFail>;

/// 只动本岛和可能跨岛的命令（4.4）的函数：在岛上当场执行，对全局状态的写经
/// [`GlobalPort`]，读全局状态读快照。
///
/// The function of an island-local or possibly cross-island command (4.4): it
/// runs on the island at once, writes global state through [`GlobalPort`], and
/// reads it from the snapshot.
pub(crate) type IslandFn = fn(
    &mut GlobalPort<'_>,
    &mut CommandWorld<'_>,
    PlayerId,
    &ParsedCommand,
) -> Result<(), CommandFail>;

/// 一个可执行节点的动作。下标是命令树节点的 ID。
///
/// The action of one executable node. The index is the command-tree node id.
#[derive(Clone, Copy)]
pub(crate) enum Action {
    Island(IslandFn),
    Spread,
    Global(CommandFn),
    Plugin(Option<usize>),
    PluginTree(usize, usize),
}

pub(crate) struct Commands {
    pub(crate) graph: CommandGraph,
    pub(crate) actions: Vec<Option<Action>>,
    /// 和 `actions` 对齐。`/gamerule` 的节点记下规则下标，别的命令是 `None`。
    ///
    /// Parallel to `actions`. `/gamerule` nodes store the rule index; other commands are `None`.
    pub(crate) rules: Vec<Option<u16>>,
    plugin_roots: std::collections::BTreeMap<String, PluginRoot>,
    node_permissions: std::collections::BTreeMap<usize, String>,
    /// 要问权限提供者的原版命令，没有提供者时是空的。
    /// Vanilla roots the permission provider is asked about; empty without one.
    vanilla: Vec<rights::Vanilla>,
    trees: TreeFrames,
}

/// 装了插件以后多出来的一个顶层命令。 / A top-level command added when plugins are installed.
#[derive(Default)]
struct PluginRoot {
    /// 谁登记的；服务端自己的 `/plugins` 是空的。 / Who added it; none for the server's `/plugins`.
    plugin: Option<usize>,
    /// 执行时要不要整个世界。 / Whether running it borrows the whole world.
    world: bool,
}

/// 编好的命令树包，权限相同的人共用一份。包的内容只由这棵树、权限等级和插件逐节点的决定
/// 算出来；树建好以后不再改（装插件时整棵重建，这份缓存跟着旧树一起丢），后两样就是键，
/// 所以不会过期。
///
/// Encoded command tree packets, one per distinct set of permissions. A packet depends only on
/// this tree, the permission level and the plugins' per-node decisions. The tree never changes
/// once built (installing plugins builds a new one, dropping this cache with the old), and the
/// other two are the key, so an entry cannot go stale.
#[derive(Default)]
struct TreeFrames(Mutex<HashMap<TreeKey, Arc<SharedFrames>>>);

/// 权限等级，和按节点先后排的插件决定（没有时是空的）。
///
/// The permission level and the plugins' decisions in node order (empty without any).
type TreeKey = (u8, Vec<u8>);

impl TreeFrames {
    /// 每种插件决定各占一份，最多留这么多。
    ///
    /// Every distinct set of plugin decisions takes an entry; keep at most this many.
    const KEPT: usize = 16;

    fn get_or_encode(
        &self,
        key: TreeKey,
        encode: impl FnOnce() -> Result<Vec<u8>, FrameError>,
    ) -> Result<Arc<SharedFrames>, FrameError> {
        let mut kept = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(frames) = kept.get(&key) {
            return Ok(Arc::clone(frames));
        }
        let frames = Arc::new(SharedFrames::new(encode()?));
        if kept.len() >= Self::KEPT {
            kept.clear();
        }
        kept.insert(key, Arc::clone(&frames));
        Ok(frames)
    }
}

fn reject_unsigned_signable(region: &mut Region, id: PlayerId, command: &str) {
    let name = region
        .players
        .get(&id)
        .map(|player| player.name.as_str())
        .unwrap_or_default();
    // 官方 `performUnsignedChatCommand` 先记一条错误日志，再 `player.sendSystemMessage`，
    // 后者对隐藏聊天抑制这条红色消息。
    //
    // Official `performUnsignedChatCommand` logs an error, then calls `player.sendSystemMessage`,
    // which suppresses this red message for hidden chat.
    error!(
        player = %name,
        %command,
        "received unsigned command packet, but the command requires signable arguments"
    );
    let content = mc_bamboo_protocol::text::Component::translate(
        "chat.disabled.invalid_command_signature",
        [],
    )
    .color(mc_bamboo_protocol::text::Color::Red);
    crate::chat::send_system_message(region, id, &content, false);
}

pub(crate) fn commands() -> &'static Commands {
    static COMMANDS: OnceLock<Commands> = OnceLock::new();
    COMMANDS.get_or_init(catalog::build)
}

pub(crate) fn plugin_commands(hooks: &mc_bamboo_plugin::HookTable) -> Commands {
    plugin_tree::build(hooks)
}
pub(crate) fn region_commands(region: &Region) -> &Commands {
    region
        .plugins
        .as_ref()
        .and_then(|p| p.session.commands.as_deref())
        .unwrap_or_else(|| commands())
}

fn player_graph(region: &Region, id: PlayerId, level: u8) -> std::borrow::Cow<'_, CommandGraph> {
    use std::borrow::Cow;
    let identity = region
        .players
        .get(&id)
        .map(|player| (player.uuid, player.name.as_str()));
    match rights::of(region, id, level, identity) {
        Some(rights) => Cow::Owned(rights.graph.clone()),
        None => Cow::Borrowed(&region_commands(region).graph),
    }
}

#[cfg(test)]
pub(crate) fn may_use_line(region: &Region, id: PlayerId, line: &str, level: u8) -> bool {
    player_graph(region, id, level).parse(line, level).is_ok()
}

/// 集成测试用：另建一棵树，不经过 `OnceLock`，方便对比官方的命令树报告。
///
/// Returns the graph and the executable action of every node.
pub fn test_commands() -> (CommandGraph, Vec<bool>) {
    let commands = catalog::build();
    let actions = commands
        .actions
        .iter()
        .map(Option::is_some)
        .collect::<Vec<_>>();
    (commands.graph, actions)
}

/// 进服时告诉客户端权限等级，并发送这名玩家用得了的命令树。
///
/// 官方 `PlayerList.sendPlayerPermissionLevel` 紧挨在 `player_abilities` 后面、传送前面。
///
/// On join, tell the client its permission level and send the command tree it can use.
///
/// Official `PlayerList.sendPlayerPermissionLevel` sits right after `player_abilities` and before the teleport.
pub(crate) fn send_session(region: &mut Region, id: PlayerId, level: u8, entity_id: i32) {
    let identity = region
        .players
        .get(&id)
        .filter(|_| region.plugins.is_some())
        .map(|player| (player.uuid, player.name.clone()));
    send_session_tree(
        region,
        id,
        level,
        entity_id,
        identity.as_ref().map(|(uuid, name)| (*uuid, name.as_str())),
    );
}

/// 进服时玩家行尚未插入，用登录资料决定命令权限。 / Use login facts before the player row exists.
pub(crate) fn send_join_session(
    region: &mut Region,
    id: PlayerId,
    level: u8,
    uuid: uuid::Uuid,
    name: &str,
) {
    send_session_tree(region, id, level, id.0, Some((uuid, name)));
}

fn send_session_tree(
    region: &mut Region,
    id: PlayerId,
    level: u8,
    entity_id: i32,
    identity: Option<(uuid::Uuid, &str)>,
) {
    let level = level.min(permission::OWNERS);
    region.links.send(
        id,
        &EntityEvent {
            entity_id,
            event: PERMISSION_LEVEL_ALL + level,
        },
    );
    if let Some(view) = &region.global.plugin_permissions {
        view.entered(id, region.dim);
    }
    let rights = rights::of(region, id, level, identity);
    let commands = region_commands(region);
    let graph = rights
        .as_ref()
        .map_or(&commands.graph, |rights| &rights.graph);
    let key = rights
        .as_ref()
        .map_or_else(Vec::new, |rights| rights.answers.clone());
    let frames = commands.trees.get_or_encode((level, key), || {
        let mut frames = Vec::new();
        encode_tree(&mut frames, graph, level)?;
        Ok(frames)
    });
    match frames {
        Ok(frames) => region.links.send_common(id, &frames),
        Err(error) => region.links.kick_unencodable(id, &error),
    }
}

/// 把 `level` 用得了的那部分命令树编成一个完整的包。
///
/// Encode the part of the tree `level` can use as one complete packet.
fn encode_tree(out: &mut Vec<u8>, graph: &CommandGraph, level: u8) -> Result<(), FrameError> {
    let owned = filter_tree(graph, level);
    let nodes: Vec<CommandNode<'_>> = owned.iter().map(view_node).collect();
    append_frame(
        out,
        &CommandTree {
            nodes: &nodes,
            root_index: 0,
        },
    )
}

/// 官方 `chat_command` / `chat_command_signed`。
///
/// 解析、签名校验和刷屏计数在岛上做。本岛类和可能跨岛类当场执行；全局类经 `port`
/// 交给主控（岛的实施计划 4.4），直接实现下也是当场执行。
///
/// Official `chat_command` / `chat_command_signed`. Parsing, signature checks
/// and spam counting happen on the island. Island and possibly cross-island
/// commands run at once; global commands go to the master through `port`
/// (island plan 4.4), which the direct implementation also runs at once.
pub(crate) fn on_player_command(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    command: &str,
    signed: Option<&SignedCommand>,
) {
    if let Some(signed) = signed
        && !secure_chat::apply_last_seen(region, id, &signed.last_seen)
    {
        return;
    }
    if chat::reject_illegal_command(region, id, command) {
        return;
    }
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_COMMAND) != 0
        && crate::plugin::preprocess(region, id, command)
    {
        if let Some(signed) = signed {
            let level = level_of(region, id);
            let expected = player_graph(region, id, level).signable_messages(command, level);
            secure_chat::collect_arguments(region, id, &expected, signed);
        }
        chat::detect_command_rate_spam(region, id);
        return;
    }
    let level = level_of(region, id);
    match region
        .global
        .data
        .with_parser(|| player_graph(region, id, level).parse(command, level))
    {
        Ok(parsed) => {
            if signed.is_none()
                && secure_chat::enforces(region)
                && secure_chat::has_signable_argument(&parsed.arguments)
            {
                reject_unsigned_signable(region, id, command);
            } else if signed
                .is_some_and(|signed| !secure_chat::collect_command(region, id, &parsed, signed))
            {
                // 签名对不上时系统消息已经发出去了，命令不执行。
                //
                // A signature mismatch already sent the system message. The command does not run.
            } else {
                run(port, region, id, command, parsed);
            }
        }
        Err(failure) => {
            // 官方 `performSignedChatCommand` 先对解析结果 `collectSignedArguments`，
            // 对不上才决定要不要执行。解析失败也一样，不能跳过。
            //
            // Official `performSignedChatCommand` calls `collectSignedArguments` on the
            // parse result before it decides whether to run the command. A failed parse
            // still goes through that step.
            let expected = player_graph(region, id, level).signable_messages(command, level);
            if let Some(signed) = signed {
                if secure_chat::collect_arguments(region, id, &expected, signed) {
                    feedback::report(
                        region,
                        id,
                        command,
                        &feedback::fail_parse(command, &failure.error, failure.cursor),
                    );
                }
            } else if secure_chat::enforces(region) && !expected.is_empty() {
                reject_unsigned_signable(region, id, command);
            } else {
                feedback::report(
                    region,
                    id,
                    command,
                    &feedback::fail_parse(command, &failure.error, failure.cursor),
                );
            }
        }
    }
    chat::detect_command_rate_spam(region, id);
}

/// 执行解析好的命令：本岛类当场跑，全局类交给 `port`。
///
/// Run a parsed command: island commands at once, global ones through `port`.
pub(crate) fn run(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    command: &str,
    parsed: ParsedCommand,
) {
    if crate::structure_editor::defer_place(region, source, &parsed) {
        return;
    }
    run_ready(port, region, source, command, parsed);
}

pub(crate) fn run_ready(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    command: &str,
    parsed: ParsedCommand,
) {
    if region.global.data.advancements.has_reward_functions() {
        crate::datapack::exec::in_context(port, region, |port, region| {
            dispatch_ready(port, region, source, command, parsed)
        });
    } else {
        dispatch_ready(port, region, source, command, parsed);
    }
}

fn run_spread(region: &mut CommandWorld<'_>, source: PlayerId, parsed: &ParsedCommand) {
    match spread::start(region, source, parsed, || None) {
        Ok(true) => crate::base_command_block::record_success(source),
        Ok(false) => {}
        Err(failure) => feedback::report(region, source, &parsed.input, &failure),
    }
}

fn dispatch_ready(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    command: &str,
    parsed: ParsedCommand,
) {
    // 和 `run_compiled` 一样：先站好，只碰玩家的再把各维度的玩家合到一起。
    // As in `run_compiled`: find the footing, then pool the dimensions' players for player-only
    // commands.
    let action = region_commands(region).actions.get(parsed.action);
    let action = action.copied().flatten();
    settle::settle(region, &parsed, action);
    if pools(&parsed, action) {
        return region.pooled(|region| dispatch_here(port, region, source, command, parsed));
    }
    dispatch_here(port, region, source, command, parsed);
}

/// 执行时要不要把各维度的玩家合到一起。插件的命令和原版的同名时也不算。
/// Whether running it pools the dimensions' players. Never a plugin's command, even one sharing
/// a vanilla name.
fn pools(parsed: &ParsedCommand, action: Option<Action>) -> bool {
    !matches!(action, Some(Action::Plugin(_) | Action::PluginTree(..)))
        && class::pools(&parsed.input)
}

fn dispatch_here(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    command: &str,
    parsed: ParsedCommand,
) {
    match region_commands(region)
        .actions
        .get(parsed.action)
        .and_then(|action| *action)
    {
        Some(Action::Spread) => run_spread(region, source, &parsed),
        Some(Action::Island(action)) => match action(port, region, source, &parsed) {
            Ok(()) if parsed.chain.is_empty() => crate::base_command_block::record_success(source),
            Ok(()) => {}
            Err(failure) => feedback::report(region, source, command, &failure),
        },
        Some(Action::Global(action)) => {
            flush_before_objective(port, region, &parsed);
            port.submit_in(
                region,
                GlobalEffect::Command {
                    source,
                    command: command.to_owned(),
                    parsed,
                    action,
                },
            );
        }
        Some(Action::Plugin(index)) => {
            let arguments = command.split_once(' ').map_or("", |(_, s)| s);
            match crate::plugin::command(region, index, source, arguments) {
                Ok(()) => crate::base_command_block::record_success(source),
                Err(error) => feedback::report(region, source, command, &error),
            }
        }
        Some(Action::PluginTree(tree, node)) => {
            match plugin_tree::execute(region, source, &parsed, tree, node) {
                Ok(()) => crate::base_command_block::record_success(source),
                Err(error) => feedback::report(region, source, command, &error),
            }
        }
        None => feedback::report(region, source, command, &feedback::fail("command.failed")),
    }
}

// `ServerPlayer.awardStat` 只给发生时已有的目标加分。先于建目标的命令提交，
// 排队时也要把两者的顺序带回主控。
// `ServerPlayer.awardStat` only credits existing objectives. Submit pending awards
// before creation so the queue carries that order back to the master as well.
fn flush_before_objective(port: &mut GlobalPort<'_>, region: &mut Region, parsed: &ParsedCommand) {
    if parsed.input.starts_with("scoreboard ") && parsed.get("criteria").is_some() {
        crate::scoreboard::flush_awards(port, region);
    }
}

/// 执行一条已经解析好、动作也查好的命令（函数里的命令、`/execute` 和 `return run` 的
/// 链尾），错误交给调用方。本岛类当场执行。全局类：直接实现下当场在权威的 `Global` 上执行；
/// 排队实现下（多岛时岛在自己的线程上跑函数）连同来源一起进队列，交回时由主控按顺序执行
/// （用户决定 2026-11-28 第 1 条），这里算成功。
///
/// Run a command that is already parsed and has its action resolved (commands inside
/// functions, the tail of `/execute` and `return run`), handing errors to the caller.
/// Island commands run at once. Global ones run at once on the authoritative `Global`
/// under the direct port; under the queued port (islands running functions on their own
/// threads) they are queued together with their source and the master runs them in order
/// at hand-back (user decision 2026-11-28, item 1), which counts as success here.
pub(crate) fn run_compiled(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
    action: Option<Action>,
) -> Result<(), CommandFail> {
    settle::settle(region, parsed, action);
    // 只碰玩家的命令在主控上借了几个维度时合池：别的维度的玩家临时并进当前维度那一份。
    // Player-only commands run pooled when the master lent several dimensions: the other
    // dimensions' players join the current share for the duration.
    if pools(parsed, action) {
        return region.pooled(|region| run_compiled_here(port, region, source, parsed, action));
    }
    run_compiled_here(port, region, source, parsed, action)
}

/// [`run_compiled`] 的主体：在当前那一份上执行。
///
/// The body of [`run_compiled`]: run on the current share.
fn run_compiled_here(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
    action: Option<Action>,
) -> Result<(), CommandFail> {
    if let (GlobalPort::Queued(queue), Some(Action::Plugin(_) | Action::PluginTree(..))) =
        (&mut *port, action)
    {
        // 和全局类命令一样：每个岛都跑一遍的函数，没有执行实体的来源只算主岛那一次。
        // Like global commands: of a function every island runs, only the primary island's run
        // counts for a source without an executing entity.
        if !crate::datapack::exec::keeps_global(region, source) {
            return Ok(());
        }
        // 要整个世界的命令，岛上借不出来，交给主控。
        // A command that needs the whole world cannot get it on an island and goes to the master.
        let whole = region.plugins.as_ref().is_some_and(|local| {
            needs_world(region_commands(region), &local.session.hooks, parsed)
        });
        if whole {
            let token = crate::datapack::exec::tail_mode()
                .wants_result
                .then(|| feedback::mark_pending(false));
            queue.push(GlobalEffect::Deferred {
                bound: crate::datapack::exec::Bound::current(region, source),
                command: crate::datapack::exec::share(parsed),
                receiver: crate::command_block::QueuedOutput::bind(region, source, true),
                action: run_resolved,
                token,
                // 主控那时看得到全部岛，由它选。 / The master selects: it sees every island.
                picked: select::picked::Picked::default(),
            });
            return Ok(());
        }
    }
    match action {
        Some(Action::Plugin(index)) => crate::plugin::command(
            region,
            index,
            source,
            parsed.input.split_once(' ').map_or("", |(_, s)| s),
        ),
        Some(Action::PluginTree(tree, node)) => {
            plugin_tree::execute(region, source, parsed, tree, node)
        }
        Some(Action::Spread) => spread::start(region, source, parsed, || None).map(|_| ()),
        Some(Action::Island(action)) => action(port, region, source, parsed),
        Some(Action::Global(action)) => {
            flush_before_objective(port, region, parsed);
            let global = match port {
                GlobalPort::Direct(global) => global,
                GlobalPort::Queued(queue) => {
                    return run_queued(queue, region, source, parsed, action);
                }
            };
            let outcome = apply_global_action(action, global, region, source, parsed);
            // 全局类命令可能改了 `Global`；后面的命令读的是岛上的快照（比如
            // `execute if score`）。只动计分板 / 命令存储的命令把这两份写时复制的数据换成
            // 新的引用就够了，整份快照等函数链跑完发布一次（用户决定 2026-11-28 第 3 条）；
            // 别的全局类命令照旧当场整份发布。
            // A global command may have changed `Global`; later commands read the
            // island's snapshot (`execute if score`, for one). For commands that only
            // touch the scoreboard or command storage it is enough to swap in the new
            // references of those copy-on-write parts, and the whole snapshot is
            // published once when the function chain ends (user decision 2026-11-28,
            // item 3); other global commands still publish in full at once.
            if touches_only_shared(parsed) && crate::datapack::exec::defer_publish() {
                global.refresh_shared(region);
            } else {
                global.publish(region);
            }
            outcome
        }
        None => Err(feedback::fail("command.failed")),
    }
}

/// 这条是不是插件的命令，名字和原版一样的也认得出来：插件的节点接在原版的后面。
/// Whether this is a plugin command, even under a vanilla name: plugin nodes come after vanilla's.
pub(crate) fn is_plugin(parsed: &ParsedCommand) -> bool {
    parsed.action >= commands().graph.nodes().len()
}

/// 这条是不是要整个世界的插件命令。 / Whether this is a plugin command that needs the whole world.
pub(crate) fn needs_world(
    commands: &Commands,
    hooks: &mc_bamboo_plugin::HookTable,
    parsed: &ParsedCommand,
) -> bool {
    matches!(
        commands.actions.get(parsed.action),
        Some(Some(Action::PluginTree(tree, _))) if hooks.command_trees()[*tree].world
    )
}

/// 在主控执行全局命令后提交队伍变更产生的定位栏报告。
/// Commit team waypoint reports after applying a global command on the master.
pub(crate) fn apply_global_action(
    action: CommandFn,
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let outcome = action(global, region, source, parsed);
    global.publish_team_waypoints(region);
    outcome
}

/// 主控上执行一条在岛上排给它的命令（不论本岛类还是全局类）：动作按解析结果重新查，用直接
/// 端口执行。岛上的函数碰到没有借到的维度时把链尾整条交给主控（见 `execute`）。
///
/// Run on the master a command an island queued for it (island or global alike): the
/// action is looked up again from the parse and run on the direct port. An island's
/// function hands the whole tail to the master when it reaches a dimension it did not
/// have (see `execute`).
pub(crate) fn run_resolved(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let action = region_commands(region)
        .actions
        .get(parsed.action)
        .and_then(|action| *action);
    run_compiled(
        &mut GlobalPort::Direct(global),
        region,
        source,
        parsed,
        action,
    )
}

/// 排队实现下的一条全局类命令（岛在自己的线程上跑函数，或者测试里的排队端口）：
///
/// - 只动计分板 / 命令存储的（`scoreboard`、`team`、`trigger`、目标是存储的 `data`）先在
///   岛自己的快照上试做一遍（[`with_shadow`](crate::global::with_shadow)，不出包），同一个
///   岛同一刻里后面的命令就读得到；试做成功再进队列，主控交回时在权威副本上重做。
/// - 目标是方块 / 实体的 `data` 只动这个岛，当场做，不进队列。
/// - 命令方块和矿车先用本岛设置判定能算出的反馈，失败也排队，交回时以主控为准。
/// - 其余的（`bossbar`、`schedule`……）只进队列，刻末落地。
///
/// 进队列的那一步受 [`keeps_global`](crate::datapack::exec::keeps_global) 约束：多岛时没有
/// 执行实体的来源只留主岛那一份。命令自己选了实体（`scoreboard players set @e[…]`）时每个岛各留
/// 自己选中的那一份（[`select::picked`]）；只选玩家的选择器在这个岛上选不到人时照样排队，主控
/// 重选才看得到别的岛上的人。
///
/// One global command under the queued port (islands running functions on their own
/// threads, or the queued port in tests):
///
/// - one that only touches the scoreboard / command storage (`scoreboard`, `team`,
///   `trigger`, `data` on a storage) is first applied to the island's own snapshot
///   ([`with_shadow`](crate::global::with_shadow), packets dropped) so later commands of
///   the same island and tick read it; if that succeeds it is queued and the master
///   replays it on the authoritative copy at hand-back;
/// - `data` on a block or entity only touches this island: it runs at once, unqueued;
/// - blocks and carts preview settings from the island. Even a failure goes to the
///   master for the final result;
/// - anything else (`bossbar`, `schedule`, ...) is only
///   queued and lands at the end of the tick.
///
/// Queueing obeys [`keeps_global`](crate::datapack::exec::keeps_global): with several
/// islands a source without an executing entity is kept by the primary island only. When the
/// command itself selects entities (`scoreboard players set @e[…]`) every island keeps its own
/// share ([`select::picked`]); a players-only selector that finds nobody on this island is still
/// queued, since only the master selecting again sees players of other islands.
fn run_queued(
    queue: &mut Vec<GlobalEffect>,
    region: &mut CommandWorld<'_>,
    source: PlayerId,
    parsed: &ParsedCommand,
    action: CommandFn,
) -> Result<(), CommandFail> {
    use crate::datapack::exec;

    let local = shared_root(parsed);
    let island_only = local == Some("data") && !data::targets_storage(parsed);
    let mut result = Ok(());
    let mut picked = select::picked::Picked::default();
    let mut own = false;
    if local.is_some() {
        let missing;
        (result, picked, missing) = select::picked::remember(|| {
            crate::global::with_shadow(region, !island_only, |global, region| {
                action(global, region, source, parsed)
            })
        });
        if island_only || result.is_err() && !missing {
            return result;
        }
        own = result.is_ok() && select::picked::picks_entities(parsed);
    }
    if exec::keeps_global(region, source) || own {
        if exec::bound_here(region, source) {
            picked = picked.unless_players();
        }
        let preview = previews_settings(parsed)
            && !feedback::is_silent()
            && crate::base_command_block::tracks_output(source).is_some();
        if preview {
            result = crate::global::with_settings_shadow(region, |shadow, region| {
                action(shadow, region, source, parsed)
            });
        }
        // 另一岛可能先交回，`store` 仍需跟随主控的最终结果。
        // Another island can land first. A `store` must follow the master's final result.
        let token = ((local.is_none() || result.is_err()) && exec::tail_mode().wants_result)
            .then(|| feedback::mark_pending(preview));
        queue.push(GlobalEffect::Deferred {
            bound: exec::Bound::current(region, source),
            command: exec::share(parsed),
            receiver: crate::command_block::QueuedOutput::bind(region, source, result.is_ok()),
            action,
            picked,
            token,
        });
    } else if local.is_none() && exec::tail_mode().wants_result {
        feedback::mark_unknown();
    }
    result
}

/// 仅靠岛的设置就能判断成功、返回值及输出的命令。天气的实际时长留给主控抽。
/// Commands whose success, result and output follow from local settings alone.
/// The master samples actual weather durations.
pub(crate) fn previews_settings(parsed: &ParsedCommand) -> bool {
    !is_plugin(parsed)
        && matches!(
            parsed.input.split_whitespace().next(),
            Some("time" | "difficulty" | "gamerule" | "seed" | "weather")
        )
}

/// 这条全局类命令在快照里只碰计分板（含队伍）和命令存储时，返回它的第一个词。名单是手写
/// 的，`shared_commands_touch_nothing_else` 这条测试按源码核对：这几个文件里对 `Global`
/// 的每一处访问都只落在这两份上。
///
/// The first word of this global command when, within the snapshot, it touches only the
/// scoreboard (teams included) and command storage. The list is written by hand; the
/// test `shared_commands_touch_nothing_else` checks the sources: every access to `Global`
/// in those files lands on these two.
fn shared_root(parsed: &ParsedCommand) -> Option<&'static str> {
    if is_plugin(parsed) {
        return None;
    }
    let root = parsed.input.split(' ').next().unwrap_or("");
    SHARED_ROOTS.iter().copied().find(|name| *name == root)
}

/// 排着的这条全局类命令能不能在岛的快照上重做（只碰计分板 / 命令存储，[`shared_root`]）。
///
/// Whether this held global command can be replayed on the island snapshot (it touches
/// only the scoreboard / command storage, [`shared_root`]).
pub(crate) fn replays_on_snapshot(parsed: &ParsedCommand) -> bool {
    shared_root(parsed).is_some()
}

/// 见 [`shared_root`]。
///
/// See [`shared_root`].
const SHARED_ROOTS: [&str; 4] = ["scoreboard", "team", "trigger", "data"];

/// 这条命令执行完以后岛上的快照要不要整份重发：只碰计分板 / 命令存储（[`shared_root`]）
/// 或者根本不碰快照里的东西（`schedule` 只动计划事件队列）时不用，换两份引用就够。
///
/// Whether the island snapshot can skip a full republish after this command: yes when it
/// only touches the scoreboard / command storage ([`shared_root`]) or nothing in the
/// snapshot at all (`schedule` only changes the timer queue); swapping the two
/// references is enough.
pub(crate) fn touches_only_shared(parsed: &ParsedCommand) -> bool {
    shared_root(parsed).is_some() || parsed.input.split(' ').next() == Some("schedule")
}

/// 执行非玩家来源的命令，共用命令树和来源的权限。
///
/// Run a non-player command through the shared command tree with the source's permissions.
pub(crate) fn run_prefixed(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    line: &str,
) {
    let command = line.strip_prefix('/').unwrap_or(line);
    match region.global.data.with_parser(|| {
        let level = source::level(region, id);
        player_graph(region, id, level).parse(command, level)
    }) {
        Ok(parsed) => run(port, region, id, command, parsed),
        Err(failure) => feedback::report(
            region,
            id,
            command,
            &feedback::fail_parse(command, &failure.error, failure.cursor),
        ),
    }
}

/// 插件排的一条命令（`run_command`）：在主控上当场跑完，交出结果值，没做成是 0。来源的等级由
/// 调用方绑好。
///
/// A command queued by a plugin (`run_command`): run it to the end on the master and hand back its
/// result value, zero when it failed. The caller has bound the source's level.
pub(crate) fn run_errand(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    line: &str,
) -> i32 {
    let command = line.strip_prefix('/').unwrap_or(line);
    let level = source::level(region, id);
    let parsed = match region
        .global
        .data
        .with_parser(|| player_graph(region, id, level).parse(command, level))
    {
        Ok(parsed) => parsed,
        Err(failure) => {
            let failure = feedback::fail_parse(command, &failure.error, failure.cursor);
            feedback::report(region, id, command, &failure);
            return 0;
        }
    };
    if crate::structure_editor::defer_place(region, id, &parsed) {
        return 1;
    }
    let action = region_commands(region)
        .actions
        .get(parsed.action)
        .copied()
        .flatten();
    let port = &mut GlobalPort::Direct(global);
    execute::run_for_result(port, region, id, &parsed, action).unwrap_or_else(|failure| {
        feedback::report(region, id, command, &failure);
        0
    })
}

/// 命令方块的 `Commands.performPrefixedCommand`。直接端口下和 [`run_prefixed`] 一样。
/// 排队端口（多岛，岛在自己的线程上跑计划刻）下全局类命令走 [`run_compiled`]：和岛上跑函数
/// 一样连同绑定的来源（方块中心、朝向）排给主控，岛上按可见状态判定；`run` 的
/// `GlobalEffect::Command` 不带来源，主控那时已经找不到这个命令方块了。
///
/// A command block's `Commands.performPrefixedCommand`. Under the direct port this is
/// [`run_prefixed`]. Under the queued port (several islands, each running its scheduled ticks on
/// its own thread) a global command goes through [`run_compiled`]: like a function run on an
/// island it is handed to the master together with the bound source (block centre and facing)
/// and uses the visible state for feedback; `run`'s `GlobalEffect::Command` carries no source, and
/// by then the master could no longer find the command block.
pub(crate) fn run_block_command(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    line: &str,
) {
    if matches!(port, GlobalPort::Direct(_)) {
        run_prefixed(port, region, id, line);
        return;
    }
    let command = line.strip_prefix('/').unwrap_or(line);
    match region.global.data.with_parser(|| {
        let level = source::level(region, id);
        player_graph(region, id, level).parse(command, level)
    }) {
        Ok(parsed) => {
            if crate::structure_editor::defer_place(region, id, &parsed) {
                return;
            }
            let action = region_commands(region)
                .actions
                .get(parsed.action)
                .and_then(|action| *action);
            if matches!(action, Some(Action::Spread)) {
                return run_spread(region, id, &parsed);
            }
            match run_compiled(port, region, id, &parsed, action) {
                Ok(()) if parsed.chain.is_empty() => {
                    crate::base_command_block::record_success(id);
                }
                Ok(()) => {}
                Err(failure) => feedback::report(region, id, command, &failure),
            }
        }
        Err(failure) => feedback::report(
            region,
            id,
            command,
            &feedback::fail_parse(command, &failure.error, failure.cursor),
        ),
    }
}

/// 对拍用：把 `Component` 递归展开成「翻译键 + 参数 + 子组件」，不查语言表。
/// 格式和 `ExecuteOracle.java::decompose` 一致。
///
/// For oracles: recursively expand `Component` into translation keys, args and
/// siblings without a language file; matches `ExecuteOracle.java::decompose`.
#[cfg(feature = "oracle-samples")]
pub fn decompose_component(content: &mc_bamboo_protocol::text::Component) -> String {
    fn walk(tag: &mc_bamboo_nbt::Tag, out: &mut String) {
        match tag {
            mc_bamboo_nbt::Tag::String(text) => {
                out.push_str("L[");
                out.push_str(text);
                out.push(']');
            }
            mc_bamboo_nbt::Tag::Compound(entries) => {
                let translate = entries.iter().find(|(key, _)| key == "translate");
                if let Some((_, mc_bamboo_nbt::Tag::String(key))) = translate {
                    out.push_str("T[");
                    out.push_str(key);
                    out.push(']');
                    if let Some((_, mc_bamboo_nbt::Tag::List(args))) =
                        entries.iter().find(|(key, _)| key == "with")
                    {
                        for arg in args {
                            out.push('{');
                            match arg {
                                mc_bamboo_nbt::Tag::String(text) => {
                                    out.push_str("L[");
                                    out.push_str(text);
                                    out.push(']');
                                }
                                other => walk(other, out),
                            }
                            out.push('}');
                        }
                    }
                } else if let Some((_, mc_bamboo_nbt::Tag::String(text))) =
                    entries.iter().find(|(key, _)| key == "text")
                {
                    out.push_str("L[");
                    out.push_str(text);
                    out.push(']');
                } else {
                    out.push_str("C[compound]");
                }
                if let Some((_, mc_bamboo_nbt::Tag::List(extra))) =
                    entries.iter().find(|(key, _)| key == "extra")
                {
                    for child in extra {
                        out.push('+');
                        walk(child, out);
                    }
                }
            }
            mc_bamboo_nbt::Tag::List(items) => {
                for item in items {
                    walk(item, out);
                }
            }
            mc_bamboo_nbt::Tag::Byte(value) => out.push_str(&format!("S[{value}]")),
            mc_bamboo_nbt::Tag::Short(value) => out.push_str(&format!("S[{value}]")),
            mc_bamboo_nbt::Tag::Int(value) => out.push_str(&format!("S[{value}]")),
            mc_bamboo_nbt::Tag::Long(value) => out.push_str(&format!("S[{value}]")),
            mc_bamboo_nbt::Tag::Float(value) => out.push_str(&format!(
                "S[{}]",
                mc_bamboo_nbt::java_float_to_string(*value)
            )),
            mc_bamboo_nbt::Tag::Double(value) => out.push_str(&format!(
                "S[{}]",
                mc_bamboo_nbt::java_double_to_string(*value)
            )),
            other => {
                out.push_str("S[");
                out.push_str(&format!("{other:?}"));
                out.push(']');
            }
        }
    }
    let mut out = String::new();
    walk(content.tag(), &mut out);
    out
}

/// 对拍用：和 [`on_command`] 一样，但不带 `cfg(test)`，供 `mc-bamboo-vanilla` 调用。
/// 对拍用：和 [`on_command_public`] 一样，另外收集每条反馈的组件展开文本。
#[cfg(feature = "oracle-samples")]
pub(crate) fn on_command_public_feedback(
    global: &mut Global,
    region: &mut Region,
    id: PlayerId,
    command: &str,
    out: &mut Vec<String>,
) {
    let before = crate::chat::oracle_feedback::len();
    on_player_command(
        &mut GlobalPort::Direct(global),
        &mut CommandWorld::single(region),
        id,
        command,
        None,
    );
    *out = crate::chat::oracle_feedback::from(before)
        .iter()
        .map(decompose_component)
        .collect();
}

#[cfg(feature = "oracle-samples")]
pub(crate) fn on_command_public(
    global: &mut Global,
    region: &mut Region,
    id: PlayerId,
    command: &str,
) {
    on_player_command(
        &mut GlobalPort::Direct(global),
        &mut CommandWorld::single(region),
        id,
        command,
        None,
    );
}

/// 单元测试用：按 `BAMBOO_TEST_GLOBAL_PORT` 选直接或排队实现执行一条玩家命令；
/// 排队时命令执行完立刻按顺序应用攒下的改动（相当于岛马上交回）。
///
/// For unit tests: run one player command with the direct or queued port as
/// `BAMBOO_TEST_GLOBAL_PORT` selects; with the queued port the collected
/// changes are applied in order right after (as if the island handed back at once).
#[cfg(test)]
pub(crate) fn on_command(
    global: &mut Global,
    region: &mut Region,
    id: PlayerId,
    command: &str,
    signed: Option<&SignedCommand>,
) {
    match crate::global_port::PortMode::default_for_world() {
        crate::global_port::PortMode::Direct => {
            on_player_command(
                &mut GlobalPort::Direct(global),
                &mut CommandWorld::single(region),
                id,
                command,
                signed,
            );
        }
        crate::global_port::PortMode::Queued => {
            let mut queue = Vec::new();
            on_player_command(
                &mut GlobalPort::Queued(&mut queue),
                &mut CommandWorld::single(region),
                id,
                command,
                signed,
            );
            crate::global_port::apply_all(global, &mut CommandWorld::single(region), queue);
        }
    }
}

/// 官方补全。协议里没有光标，光标算在字符串末尾。最多 1000 条。
///
/// Official suggestions. The packet has no cursor, so the cursor is the end of the string.
/// At most 1000 entries.
pub(crate) fn on_suggestion(
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    transaction: i32,
    command: &str,
    snapshot: datapack_suggestions::Snapshot,
) {
    prepare_suggestions(world, id, transaction, command, snapshot, false);
}

/// 这一行的补全要不要在全部岛上选实体：`tag … remove`、`attribute … modifier …`、`scoreboard
/// players enable …` 的候选取自选中的实体，官方照执行时的规则去选。选不了的人（没有权限）不为他
/// 看别的岛。
///
/// Whether completing this line selects entities on every island: the candidates of
/// `tag … remove`, `attribute … modifier …` and `scoreboard players enable …` come from the
/// selected entities, which vanilla selects as execution does. Other islands are not looked at
/// for someone without permission.
pub(crate) fn completion_selects_entities(
    region: &Region,
    id: PlayerId,
    line: &str,
    level: u8,
) -> bool {
    let line = line.strip_prefix('/').unwrap_or(line);
    let named = |line: &str| {
        (line.starts_with("tag ") && line.contains(" remove "))
            || (line.starts_with("attribute ") && line.contains(" modifier "))
            || line
                .strip_prefix("scoreboard players enable @")
                .is_some_and(|rest| rest.contains(' '))
    };
    // 每敲一个字都会问，先看有没有可能，再去要命令树。
    // Asked on every keystroke: ask for the tree only when it can matter.
    let maybe = |line: &str| named(line.strip_prefix("minecraft:").unwrap_or(line));
    let mut tails = line.match_indices(' ').map(|(at, _)| &line[at + 1..]);
    if !maybe(line) && !tails.any(maybe) {
        return false;
    }
    region.global.data.with_parser(|| {
        let graph = player_graph(region, id, level);
        let line = completed_command(&graph, line, level);
        named(graph.canonical(line)) && may_use_root(&graph, line, level)
    })
}

/// 见 [`CommandGraph::completed_command`]。只有这两条会重定向，别的不用解析。
/// See [`CommandGraph::completed_command`]. Only these two redirect; the rest need no parsing.
fn completed_command<'a>(graph: &CommandGraph, line: &'a str, level: u8) -> &'a str {
    let name = graph.canonical(line);
    if name.starts_with("execute ") || name.starts_with("return ") {
        graph.completed_command(line, level)
    } else {
        line
    }
}

pub(crate) fn prepare_suggestions(
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    transaction: i32,
    command: &str,
    snapshot: datapack_suggestions::Snapshot,
    plugins: bool,
) -> Option<crate::plugin::suggestions::Request> {
    use command_world::Dims;

    let level = level_of(world, id);
    let mut providers = Vec::new();
    let region: &Region = world;
    let session = region
        .plugins
        .as_ref()
        .filter(|_| plugins)
        .map(|p| &p.session);
    let (body, slash) = command
        .strip_prefix('/')
        .map(|body| (body, 1))
        .unwrap_or((command, 0));
    let cursor = body.chars().count();
    let list = {
        // 官方 `getOnlinePlayerNames` 是全服的；按进服先后，和一个岛时一样。
        // Official `getOnlinePlayerNames` spans the server; in join order, as on one island.
        let sight = select::Sight::of(world, id);
        let names: std::collections::BTreeMap<PlayerId, &str> = world
            .shares()
            .flat_map(|share| &share.players)
            .filter(|(_, player)| sight.sees(player))
            .map(|(&id, player)| (id, player.name.as_str()))
            .collect();
        let names: Vec<&str> = names.into_values().collect();
        // 官方 `TriggerCommand.suggestObjectives` 要读来源玩家的分数。
        // Official `TriggerCommand.suggestObjectives` reads the source player's scores.
        let completed = region.global.data.with_parser(|| {
            let graph = player_graph(region, id, level);
            graph.canonical(completed_command(&graph, body, level))
        });
        let asker = region.players.get(&id).map_or("", |player| &player.name);
        trigger::while_suggesting(&region.global.scoreboard, asker, || {
            // 数据包补全的候选由主控拷成快照带进来，岛上的函数指针只在这次计算里读到它。
            // Data pack candidates arrive as a master-side snapshot; the island's
            // function pointers read it only for the duration of this computation.
            datapack_suggestions::while_suggesting(snapshot, || {
                tag::while_suggesting(world, id, completed, || {
                    attribute::while_suggesting(world, id, completed, || {
                        scoreboard::while_suggesting(world, id, completed, || {
                            region.global.data.with_parser(|| {
                                player_graph(region, id, level).suggestions_with(
                                    body,
                                    cursor,
                                    level,
                                    &names,
                                    |(tree, node), values, remaining| {
                                        let Some(session) = session else {
                                            return;
                                        };
                                        if let Ok(args) = plugin_tree::arguments(
                                            region,
                                            id,
                                            level,
                                            values,
                                            |name| {
                                                plugin_tree::argument_kind(
                                                    &session.hooks,
                                                    tree,
                                                    node,
                                                    name,
                                                )
                                            },
                                        ) {
                                            providers.push((
                                                tree,
                                                node,
                                                args,
                                                remaining.to_owned(),
                                            ));
                                        }
                                    },
                                )
                            })
                        })
                    })
                })
            })
        })
    };
    let mut list = list;
    if let Some(session) = session
        && let Some((tree, _, _, remaining)) = providers.first()
    {
        let player = region.players.get(&id)?;
        let plugin = session.hooks.command_trees()[*tree].plugin;
        let remaining = remaining.clone();
        let (high, low) = player.uuid.as_u64_pair();
        list.start = body
            .chars()
            .take(list.start)
            .map(char::len_utf16)
            .sum::<usize>()
            + slash;
        list.length = remaining.encode_utf16().count();
        return Some(crate::plugin::suggestions::Request {
            plugin,
            player: id,
            transaction,
            input: mc_bamboo_plugin::SuggestionInput {
                player: player.name.clone(),
                uuid: mc_bamboo_plugin::abi::Uuid { high, low },
                level,
                input: command.to_owned(),
                cursor: command.encode_utf16().count() as u32,
                remaining,
                arguments: Vec::new(),
            },
            providers: providers
                .into_iter()
                .map(|(tree, node, args, _)| (tree, node, args))
                .collect(),
            list,
        });
    }
    list.start += slash;
    send_suggestions(world, id, transaction, &list);
    None
}

pub(crate) fn send_suggestions(
    region: &mut Region,
    id: PlayerId,
    transaction: i32,
    list: &mc_bamboo_command::SuggestionList,
) {
    let values: Vec<Suggestion<'_>> = list
        .values
        .iter()
        .take(1000)
        .map(|text| Suggestion {
            text,
            tooltip: None,
        })
        .collect();
    region.links.send(
        id,
        &CommandSuggestions {
            id: transaction,
            start: list.start as i32,
            length: list.length as i32,
            suggestions: &values,
        },
    );
}

struct OwnedNode {
    kind: OwnedKind,
    executable: bool,
    redirect: Option<i32>,
    restricted: bool,
    children: Vec<i32>,
}

enum OwnedKind {
    Root,
    Literal(String),
    Argument {
        name: String,
        parser: i32,
        properties: ArgumentProperties,
        suggestion: Option<&'static str>,
    },
}

fn filter_tree(graph: &CommandGraph, level: u8) -> Vec<OwnedNode> {
    let mut owned = Vec::new();
    let mut map = vec![None; graph.nodes().len()];
    walk(graph, graph.root(), level, &mut map, &mut owned);
    for node in &mut owned {
        if let Some(target) = node.redirect {
            node.redirect = map.get(target as usize).copied().flatten();
        }
    }
    owned
}

fn walk(
    graph: &CommandGraph,
    id: usize,
    level: u8,
    map: &mut [Option<i32>],
    owned: &mut Vec<OwnedNode>,
) -> Option<i32> {
    if !graph.can_use(id, level) {
        return None;
    }
    let index = owned.len() as i32;
    map[id] = Some(index);
    let node = graph.node(id);
    owned.push(OwnedNode {
        kind: owned_kind(node),
        executable: node.executable,
        redirect: node.redirect.map(|target| target as i32),
        restricted: graph.restricted(id),
        children: Vec::new(),
    });
    let children: Vec<usize> = node.children.clone();
    let mut child_indexes = Vec::new();
    for child in children {
        if let Some(child_index) = walk(graph, child, level, map, owned) {
            child_indexes.push(child_index);
        }
    }
    owned[index as usize].children = child_indexes;
    Some(index)
}

fn owned_kind(node: &mc_bamboo_command::Node) -> OwnedKind {
    match &node.kind {
        NodeKind::Root => OwnedKind::Root,
        NodeKind::Literal(literal) => OwnedKind::Literal(literal.clone()),
        NodeKind::Argument { name, kind } => OwnedKind::Argument {
            name: name.clone(),
            parser: kind.parser_id(),
            properties: argument_properties(kind),
            suggestion: node.suggestion,
        },
    }
}

fn argument_properties(kind: &ArgumentType) -> ArgumentProperties {
    match *kind {
        ArgumentType::Integer { min, max } => ArgumentProperties::Integer { min, max },
        ArgumentType::Long { min, max } => ArgumentProperties::Long { min, max },
        ArgumentType::Float { min, max } => ArgumentProperties::Float { min, max },
        ArgumentType::Double { min, max } => ArgumentProperties::Double { min, max },
        ArgumentType::String(StringKind::SingleWord) => {
            ArgumentProperties::String(StringProperty::SingleWord)
        }
        ArgumentType::String(StringKind::Quotable) => {
            ArgumentProperties::String(StringProperty::QuotablePhrase)
        }
        ArgumentType::String(StringKind::Greedy) => {
            ArgumentProperties::String(StringProperty::GreedyPhrase)
        }
        ArgumentType::Entity {
            single,
            players_only,
        } => ArgumentProperties::Entity {
            single,
            players_only,
        },
        ArgumentType::Time { minimum } => ArgumentProperties::Time { minimum },
        ArgumentType::Resource { registry } => ArgumentProperties::Registry(registry),
        ArgumentType::ScoreHolder { multiple } => ArgumentProperties::ScoreHolder { multiple },
        ArgumentType::Bool
        | ArgumentType::GameMode
        | ArgumentType::GameProfile
        | ArgumentType::EntityAnchor
        | ArgumentType::BlockPos
        | ArgumentType::Vec3
        | ArgumentType::Vec3Uncentered
        | ArgumentType::Vec2
        | ArgumentType::Rotation
        | ArgumentType::BlockState
        | ArgumentType::BlockPredicate
        | ArgumentType::Item
        | ArgumentType::ItemPredicate
        | ArgumentType::Message
        | ArgumentType::Component
        | ArgumentType::Particle
        | ArgumentType::ResourceLocation
        | ArgumentType::Dimension
        | ArgumentType::IntRange
        | ArgumentType::LootTable
        | ArgumentType::ItemSlot
        | ArgumentType::Objective
        | ArgumentType::Team
        | ArgumentType::Criteria
        | ArgumentType::Operation
        | ArgumentType::DisplaySlot
        | ArgumentType::Style
        | ArgumentType::HexColor
        | ArgumentType::TeamColor
        | ArgumentType::CompoundTag
        | ArgumentType::Swizzle
        | ArgumentType::NbtPath
        | ArgumentType::Heightmap
        | ArgumentType::SlotSource
        | ArgumentType::LootPredicate
        | ArgumentType::Dialog
        | ArgumentType::LootModifier
        | ArgumentType::FloatRange
        | ArgumentType::Function
        | ArgumentType::NbtTag
        | ArgumentType::ContextIntProvider
        | ArgumentType::ContextFloatProvider
        | ArgumentType::ItemSlots
        | ArgumentType::SwingAnimation
        | ArgumentType::ColumnPos
        | ArgumentType::Uuid
        | ArgumentType::TemplateRotation
        | ArgumentType::TemplateMirror
        | ArgumentType::Feature => ArgumentProperties::None,
        ArgumentType::ResourceOrTag { registry }
        | ArgumentType::ResourceOrTagKey { registry }
        | ArgumentType::ResourceKey { registry }
        | ArgumentType::ResourceSelector { registry } => ArgumentProperties::Registry(registry),
    }
}

fn view_node(node: &OwnedNode) -> CommandNode<'_> {
    let kind = match &node.kind {
        OwnedKind::Root => CommandNodeKind::Root,
        OwnedKind::Literal(literal) => CommandNodeKind::Literal(literal),
        OwnedKind::Argument {
            name,
            parser,
            properties,
            suggestion,
        } => CommandNodeKind::Argument(ArgumentNode {
            name,
            parser: *parser,
            properties: properties.clone(),
            suggestion: *suggestion,
        }),
    };
    CommandNode {
        kind,
        executable: node.executable,
        redirect: node.redirect,
        restricted: node.restricted,
        children: &node.children,
    }
}

/// 命令来源的权限等级。控制台来源固定 4（官方 `LevelBasedPermissionSet.OWNER`），
/// 其余按玩家表；查不到的玩家退回 `permission::ALL`。
///
/// Permission level of a command source. The console source is always 4
/// (official `LevelBasedPermissionSet.OWNER`); players use their level, missing ones
/// fall back to `permission::ALL`.
fn level_of(region: &impl crate::command::command_world::Dims, id: PlayerId) -> u8 {
    source::level(region, id)
}

#[cfg(test)]
pub(crate) mod tests {
    use mc_bamboo_blocks::BlockState;
    use mc_bamboo_core::{BlockPos, Vec3};
    use mc_bamboo_data::blocks;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use mc_bamboo_world::flat;
    use uuid::Uuid;

    use super::*;
    use crate::{global::Global, inbound::PlayerId, player::Player, region::Region};

    pub(crate) fn world_with(name: &str, level: u8) -> (Global, Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::from_u128(1),
            name.to_owned(),
            GameMode::Creative,
            ClientInformation::default(),
            Vec3::new(8.5, f64::from(flat::surface_y() + 1), 8.5),
        );
        player.permission_level = level;
        player.is_op = level > 0;
        // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
        // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
        player.motion.mark_loaded();
        region.insert_player(player);
        (Global::default(), region, id)
    }

    /// 权限相同的人拿到同一份编好的树，内容和当场编的逐字节相同；等级不同各是各的。
    ///
    /// Players with the same permissions get one encoded tree, byte for byte what encoding on
    /// the spot gives; other levels get their own.
    #[test]
    fn the_tree_packet_is_shared_only_within_a_level() {
        let commands = catalog::build();
        let get = |level| {
            commands
                .trees
                .get_or_encode((level, Vec::new()), || {
                    let mut out = Vec::new();
                    encode_tree(&mut out, &commands.graph, level).map(|()| out)
                })
                .expect("encodes")
        };
        let mut lengths = std::collections::BTreeSet::new();
        for level in 0..=permission::OWNERS {
            let frames = get(level);
            let mut fresh = Vec::new();
            encode_tree(&mut fresh, &commands.graph, level).expect("encodes");
            assert_eq!(frames.raw(), fresh, "level {level}");
            assert!(Arc::ptr_eq(&frames, &get(level)));
            lengths.insert(fresh.len());
        }
        assert!(lengths.len() > 2, "levels see different trees: {lengths:?}");
    }

    /// 一段源码里最里面那个还没闭合的 `(` 前面的标识符：`global` 是传给谁的。
    ///
    /// The identifier before the innermost unclosed `(` of a source prefix: whom
    /// `global` is passed to.
    fn callee_of(prefix: &str) -> &str {
        let mut depth = 0;
        for (at, character) in prefix.char_indices().rev() {
            match character {
                ')' => depth += 1,
                '(' if depth > 0 => depth -= 1,
                '(' => {
                    let head = prefix[..at].trim_end();
                    let start = head
                        .rfind(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .map_or(0, |index| index + 1);
                    return &head[start..];
                }
                _ => {}
            }
        }
        ""
    }

    /// [`SHARED_ROOTS`] 这份手写名单的核对（用户决定 2026-11-28 第 3 条的收尾）。名单里的
    /// 命令执行完以后岛上的快照只换计分板和命令存储两份引用，所以它们对权威 `Global` 的
    /// 访问必须只落在这两份上。这里逐个文件扫源码：每一处 `global.<成员>` 的成员都在
    /// 允许的三个里；`global` 整个传下去时，接它的函数要么定义在同一个文件里（同样被扫），
    /// 要么是名单上另一个被扫的文件里的函数。以后有人在这些文件里碰了别的全局状态，
    /// 这条测试会失败，那时要么把命令移出名单，要么改成整份发布。
    ///
    /// The check of the hand-written [`SHARED_ROOTS`] list (closing user decision
    /// 2026-11-28, item 3). After a listed command only the scoreboard and command-storage
    /// references of the island snapshot are swapped, so its accesses to the authoritative
    /// `Global` must land on those two alone. This scans the sources file by file: the
    /// member of every `global.<member>` is one of the three allowed; where `global` is
    /// passed on whole, the receiving function is defined in the same file (and scanned
    /// too) or is a listed function of another scanned file. If someone later touches
    /// other global state in these files this test fails, and the command must leave the
    /// list or publish in full.
    #[test]
    fn shared_commands_touch_nothing_else() {
        const FILES: [(&str, &str); 5] = [
            ("scoreboard.rs", include_str!("scoreboard.rs")),
            ("team.rs", include_str!("team.rs")),
            ("trigger.rs", include_str!("trigger.rs")),
            ("data.rs", include_str!("data.rs")),
            ("data_source.rs", include_str!("data_source.rs")),
        ];
        const MEMBERS: [&str; 3] = ["scoreboard", "scoreboard_mut", "command_storage"];
        // 跨文件接 `global` 的函数，都在上面被扫的文件里。
        // Functions taking `global` across files, all inside the scanned files above.
        const ACROSS: [&str; 4] = ["read", "write", "read_in", "write_in"];
        let mut checked = 0;
        for (name, text) in FILES {
            let body = text.split("#[cfg(test)]\nmod tests").next().unwrap_or(text);
            let code = body
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            let local: std::collections::BTreeSet<&str> = code
                .match_indices("fn ")
                .map(|(at, _)| {
                    let rest = &code[at + 3..];
                    let end = rest
                        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
                        .unwrap_or(rest.len());
                    &rest[..end]
                })
                .collect();
            let word = |c: char| c.is_alphanumeric() || c == '_';
            for (at, _) in code.match_indices("global") {
                let rest = &code[at + "global".len()..];
                // 别的标识符的一部分、岛上快照的字段（`region.global`）、路径和参数声明。
                // Part of another identifier, the island snapshot field
                // (`region.global`), paths and parameter declarations.
                if code[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| word(c) || c == '.')
                    || rest.chars().next().is_some_and(|c| word(c) || c == ':')
                {
                    continue;
                }
                checked += 1;
                // 方法链可以换行写：`global` 后面隔着空白才是 `.成员`。
                // A method chain may break the line: `.member` can follow `global`
                // after whitespace.
                if let Some(member) = rest.trim_start().strip_prefix('.') {
                    let end = member.find(|c: char| !word(c)).unwrap_or(member.len());
                    assert!(
                        MEMBERS.contains(&&member[..end]),
                        "{name}: global.{} 不在计分板 / 命令存储里",
                        &member[..end]
                    );
                    continue;
                }
                let callee = callee_of(&code[..at]);
                assert!(
                    local.contains(callee) || ACROSS.contains(&callee),
                    "{name}: 把 global 传给了没被核对的 {callee}"
                );
            }
        }
        assert!(checked > 100, "扫到的访问太少（{checked}），核对失效了");
        // 名单里的每个词都是注册过的顶层命令。
        // Every listed word is a registered root command.
        let graph = &commands().graph;
        for root in SHARED_ROOTS {
            assert!(
                graph
                    .node(graph.root())
                    .children
                    .iter()
                    .any(|&child| matches!(
                        &graph.node(child).kind,
                        NodeKind::Literal(name) if name == root
                    )),
                "{root} 不是顶层命令"
            );
        }
    }

    #[test]
    fn permission_zero_parses_list_and_rejects_selectors() {
        let commands = commands();
        assert!(commands.graph.parse("list", 0).is_ok());
        let error = commands.graph.parse("msg @a hi", 0).unwrap_err();
        assert_eq!(error.error.key, "argument.entity.selector.not_allowed");
        assert!(commands.graph.parse("gamemode creative", 0).is_err());
    }

    #[test]
    fn setblock_places_stone_above_the_surface() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        let y = flat::surface_y() + 1;
        on_command(
            &mut global,
            &mut region,
            id,
            &format!("setblock 8 {y} 8 stone"),
            None,
        );
        assert_eq!(
            region.chunks.block(BlockPos::new(8, y, 8)),
            Some(BlockState(blocks::STONE).0)
        );
    }

    #[test]
    fn time_set_keeps_partial_when_already_there_and_clears_it_otherwise() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        global
            .clock_named_mut("minecraft:overworld")
            .expect("overworld clock")
            .partial_tick = 0.5;
        // 官方新时钟从 0 刻起；显式设到 6000 才能复现「已经在这个时刻」的分支。
        //
        // Official fresh clocks start at tick 0; explicitly set 6000 to reach
        // the "already at time" branch.
        on_command(&mut global, &mut region, id, "time set 6000", None);
        global
            .clock_named_mut("minecraft:overworld")
            .expect("overworld clock")
            .partial_tick = 0.5;
        on_command(&mut global, &mut region, id, "time set 6000", None);
        assert_eq!(global.clock().total_ticks, 6000);
        assert_eq!(global.clock().partial_tick, 0.5);
        on_command(&mut global, &mut region, id, "time set 1000", None);
        assert_eq!(global.clock().total_ticks, 1000);
        assert_eq!(global.clock().partial_tick, 0.0);
    }

    #[test]
    fn gamemode_survival_clears_creative_and_give_adds_stone() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(&mut global, &mut region, id, "gamemode survival", None);
        assert_eq!(region.players[&id].game_mode, GameMode::Survival);
        on_command(&mut global, &mut region, id, "give Kitten stone 3", None);
        let count: i32 = region.players[&id]
            .inventory
            .slots
            .iter()
            .filter(|stack| stack.item == mc_bamboo_data::items::STONE)
            .map(|stack| stack.count)
            .sum();
        assert_eq!(count, 3);
    }
}

#[cfg(test)]
mod official_tree {
    use mc_bamboo_command::NodeKind;

    use crate::command::commands;

    /// 官方 `commands.json` 里所有可执行节点的路径（去掉根命令名之前的斜杠）。
    ///
    /// Every executable node path in the official `commands.json`.
    const OFFICIAL: &[&str] = &[
        "/scoreboard/objectives/add/objective/criteria",
        "/scoreboard/objectives/add/objective/criteria/displayName",
        "/scoreboard/objectives/list",
        "/scoreboard/objectives/modify/objective/displayautoupdate/value",
        "/scoreboard/objectives/modify/objective/displayname/displayName",
        "/scoreboard/objectives/modify/objective/numberformat",
        "/scoreboard/objectives/modify/objective/numberformat/blank",
        "/scoreboard/objectives/modify/objective/numberformat/fixed/contents",
        "/scoreboard/objectives/modify/objective/numberformat/styled/style",
        "/scoreboard/objectives/modify/objective/rendertype/hearts",
        "/scoreboard/objectives/modify/objective/rendertype/integer",
        "/scoreboard/objectives/remove/objective",
        "/scoreboard/objectives/setdisplay/slot",
        "/scoreboard/objectives/setdisplay/slot/objective",
        "/scoreboard/players/add/targets/objective/score",
        "/scoreboard/players/display/name/targets/objective",
        "/scoreboard/players/display/name/targets/objective/name",
        "/scoreboard/players/display/numberformat/targets/objective",
        "/scoreboard/players/display/numberformat/targets/objective/blank",
        "/scoreboard/players/display/numberformat/targets/objective/fixed/contents",
        "/scoreboard/players/display/numberformat/targets/objective/styled/style",
        "/scoreboard/players/enable/targets/objective",
        "/scoreboard/players/get/target/objective",
        "/scoreboard/players/list",
        "/scoreboard/players/list/target",
        "/scoreboard/players/operation/targets/targetObjective/operation/source/sourceObjective",
        "/scoreboard/players/remove/targets/objective/score",
        "/scoreboard/players/reset/targets",
        "/scoreboard/players/reset/targets/objective",
        "/scoreboard/players/set/targets/objective/score",
        "/team/add/team",
        "/team/add/team/displayName",
        "/team/empty/team",
        "/team/join/team",
        "/team/join/team/members",
        "/team/leave/members",
        "/team/list",
        "/team/list/team",
        "/team/modify/team/collisionRule/always",
        "/team/modify/team/collisionRule/never",
        "/team/modify/team/collisionRule/pushOtherTeams",
        "/team/modify/team/collisionRule/pushOwnTeam",
        "/team/modify/team/color/reset",
        "/team/modify/team/color/value",
        "/team/modify/team/deathMessageVisibility/always",
        "/team/modify/team/deathMessageVisibility/hideForOtherTeams",
        "/team/modify/team/deathMessageVisibility/hideForOwnTeam",
        "/team/modify/team/deathMessageVisibility/never",
        "/team/modify/team/displayName/displayName",
        "/team/modify/team/friendlyFire/allowed",
        "/team/modify/team/nametagVisibility/always",
        "/team/modify/team/nametagVisibility/hideForOtherTeams",
        "/team/modify/team/nametagVisibility/hideForOwnTeam",
        "/team/modify/team/nametagVisibility/never",
        "/team/modify/team/prefix/prefix",
        "/team/modify/team/seeFriendlyInvisibles/allowed",
        "/team/modify/team/suffix/suffix",
        "/team/remove/team",
        "/bossbar/add/id/name",
        "/bossbar/get/id/max",
        "/bossbar/get/id/players",
        "/bossbar/get/id/value",
        "/bossbar/get/id/visible",
        "/bossbar/list",
        "/bossbar/remove/id",
        "/bossbar/set/id/color/blue",
        "/bossbar/set/id/color/green",
        "/bossbar/set/id/color/pink",
        "/bossbar/set/id/color/purple",
        "/bossbar/set/id/color/red",
        "/bossbar/set/id/color/white",
        "/bossbar/set/id/color/yellow",
        "/bossbar/set/id/max/max",
        "/bossbar/set/id/name/name",
        "/bossbar/set/id/players",
        "/bossbar/set/id/players/targets",
        "/bossbar/set/id/style/notched_10",
        "/bossbar/set/id/style/notched_12",
        "/bossbar/set/id/style/notched_20",
        "/bossbar/set/id/style/notched_6",
        "/bossbar/set/id/style/progress",
        "/bossbar/set/id/value/value",
        "/bossbar/set/id/visible/visible",
        "tellraw/targets/message",
        "title/targets/actionbar/title",
        "title/targets/clear",
        "title/targets/reset",
        "title/targets/subtitle/title",
        "title/targets/times/fadeIn/stay/fadeOut",
        "title/targets/title/title",
        "playsound/sound",
        "playsound/sound/ambient",
        "playsound/sound/ambient/targets",
        "playsound/sound/ambient/targets/pos",
        "playsound/sound/ambient/targets/pos/volume",
        "playsound/sound/ambient/targets/pos/volume/pitch",
        "playsound/sound/ambient/targets/pos/volume/pitch/minVolume",
        "playsound/sound/block",
        "playsound/sound/block/targets",
        "playsound/sound/block/targets/pos",
        "playsound/sound/block/targets/pos/volume",
        "playsound/sound/block/targets/pos/volume/pitch",
        "playsound/sound/block/targets/pos/volume/pitch/minVolume",
        "playsound/sound/hostile",
        "playsound/sound/hostile/targets",
        "playsound/sound/hostile/targets/pos",
        "playsound/sound/hostile/targets/pos/volume",
        "playsound/sound/hostile/targets/pos/volume/pitch",
        "playsound/sound/hostile/targets/pos/volume/pitch/minVolume",
        "playsound/sound/master",
        "playsound/sound/master/targets",
        "playsound/sound/master/targets/pos",
        "playsound/sound/master/targets/pos/volume",
        "playsound/sound/master/targets/pos/volume/pitch",
        "playsound/sound/master/targets/pos/volume/pitch/minVolume",
        "playsound/sound/music",
        "playsound/sound/music/targets",
        "playsound/sound/music/targets/pos",
        "playsound/sound/music/targets/pos/volume",
        "playsound/sound/music/targets/pos/volume/pitch",
        "playsound/sound/music/targets/pos/volume/pitch/minVolume",
        "playsound/sound/neutral",
        "playsound/sound/neutral/targets",
        "playsound/sound/neutral/targets/pos",
        "playsound/sound/neutral/targets/pos/volume",
        "playsound/sound/neutral/targets/pos/volume/pitch",
        "playsound/sound/neutral/targets/pos/volume/pitch/minVolume",
        "playsound/sound/player",
        "playsound/sound/player/targets",
        "playsound/sound/player/targets/pos",
        "playsound/sound/player/targets/pos/volume",
        "playsound/sound/player/targets/pos/volume/pitch",
        "playsound/sound/player/targets/pos/volume/pitch/minVolume",
        "playsound/sound/record",
        "playsound/sound/record/targets",
        "playsound/sound/record/targets/pos",
        "playsound/sound/record/targets/pos/volume",
        "playsound/sound/record/targets/pos/volume/pitch",
        "playsound/sound/record/targets/pos/volume/pitch/minVolume",
        "playsound/sound/ui",
        "playsound/sound/ui/targets",
        "playsound/sound/ui/targets/pos",
        "playsound/sound/ui/targets/pos/volume",
        "playsound/sound/ui/targets/pos/volume/pitch",
        "playsound/sound/ui/targets/pos/volume/pitch/minVolume",
        "playsound/sound/voice",
        "playsound/sound/voice/targets",
        "playsound/sound/voice/targets/pos",
        "playsound/sound/voice/targets/pos/volume",
        "playsound/sound/voice/targets/pos/volume/pitch",
        "playsound/sound/voice/targets/pos/volume/pitch/minVolume",
        "playsound/sound/weather",
        "playsound/sound/weather/targets",
        "playsound/sound/weather/targets/pos",
        "playsound/sound/weather/targets/pos/volume",
        "playsound/sound/weather/targets/pos/volume/pitch",
        "playsound/sound/weather/targets/pos/volume/pitch/minVolume",
        "particle/name",
        "particle/name/pos",
        "particle/name/pos/delta/speed/count",
        "particle/name/pos/delta/speed/count/force",
        "particle/name/pos/delta/speed/count/force/viewers",
        "particle/name/pos/delta/speed/count/normal",
        "particle/name/pos/delta/speed/count/normal/viewers",
        "op/targets",
        "deop/targets",
        "ban/targets",
        "ban/targets/reason",
        "ban-ip/target",
        "ban-ip/target/reason",
        "banlist",
        "banlist/ips",
        "banlist/players",
        "pardon/targets",
        "pardon-ip/target",
        "whitelist/add/targets",
        "whitelist/list",
        "whitelist/off",
        "whitelist/on",
        "whitelist/reload",
        "whitelist/remove/targets",
        "stop",
        "setidletimeout/minutes",
        "transfer/hostname",
        "transfer/hostname/port",
        "transfer/hostname/port/players",
        "version",
    ];

    /// 深度优先枚举我们树里从新增根命令出发的可执行节点路径。
    ///
    /// Enumerate executable node paths below the newly added root commands.
    fn ours() -> Vec<String> {
        let graph = &commands().graph;
        let mut out = Vec::new();
        let mut stack: Vec<(usize, String)> = graph
            .node(graph.root())
            .children
            .iter()
            .filter_map(|&child| match &graph.node(child).kind {
                NodeKind::Literal(name)
                    if matches!(
                        name.as_str(),
                        "scoreboard"
                            | "team"
                            | "bossbar"
                            | "tellraw"
                            | "title"
                            | "playsound"
                            | "particle"
                            | "op"
                            | "deop"
                            | "ban"
                            | "ban-ip"
                            | "banlist"
                            | "pardon"
                            | "pardon-ip"
                            | "whitelist"
                            | "stop"
                            | "setidletimeout"
                            | "transfer"
                            | "version"
                    ) =>
                {
                    Some((child, name.clone()))
                }
                _ => None,
            })
            .collect();
        while let Some((id, path)) = stack.pop() {
            let node = graph.node(id);
            if node.executable {
                out.push(path.clone());
            }
            for &child in &node.children {
                let name = match &graph.node(child).kind {
                    NodeKind::Literal(name) => name.clone(),
                    NodeKind::Argument { name, .. } => name.clone(),
                    NodeKind::Root => continue,
                };
                stack.push((child, format!("{path}/{name}")));
            }
        }
        out.sort();
        out.dedup();
        out
    }

    #[test]
    fn executable_nodes_match_the_official_tree() {
        let mut expected: Vec<String> = OFFICIAL
            .iter()
            .map(|path| path.trim_start_matches('/').to_owned())
            .collect();
        expected.sort();
        let actual = ours();
        let missing: Vec<&String> = expected
            .iter()
            .filter(|path| !actual.contains(path))
            .collect();
        let extra: Vec<&String> = actual
            .iter()
            .filter(|path| !expected.contains(path))
            .collect();
        assert!(missing.is_empty(), "缺节点: {missing:?}");
        assert!(extra.is_empty(), "多节点: {extra:?}");
    }
    /// 官方 `commands.json` 里所有参数节点的解析器名。
    ///
    /// Every argument node's parser name in the official `commands.json`.
    const OFFICIAL_PARSERS: &[(&str, &str)] = &[
        ("/scoreboard/objectives/add/objective", "brigadier:string"),
        (
            "/scoreboard/objectives/add/objective/criteria",
            "minecraft:objective_criteria",
        ),
        (
            "/scoreboard/objectives/add/objective/criteria/displayName",
            "minecraft:component",
        ),
        (
            "/scoreboard/objectives/modify/objective",
            "minecraft:objective",
        ),
        (
            "/scoreboard/objectives/modify/objective/displayautoupdate/value",
            "brigadier:bool",
        ),
        (
            "/scoreboard/objectives/modify/objective/displayname/displayName",
            "minecraft:component",
        ),
        (
            "/scoreboard/objectives/modify/objective/numberformat/fixed/contents",
            "minecraft:component",
        ),
        (
            "/scoreboard/objectives/modify/objective/numberformat/styled/style",
            "minecraft:style",
        ),
        (
            "/scoreboard/objectives/remove/objective",
            "minecraft:objective",
        ),
        (
            "/scoreboard/objectives/setdisplay/slot",
            "minecraft:scoreboard_slot",
        ),
        (
            "/scoreboard/objectives/setdisplay/slot/objective",
            "minecraft:objective",
        ),
        ("/scoreboard/players/add/targets", "minecraft:score_holder"),
        (
            "/scoreboard/players/add/targets/objective",
            "minecraft:objective",
        ),
        (
            "/scoreboard/players/add/targets/objective/score",
            "brigadier:integer",
        ),
        (
            "/scoreboard/players/display/name/targets",
            "minecraft:score_holder",
        ),
        (
            "/scoreboard/players/display/name/targets/objective",
            "minecraft:objective",
        ),
        (
            "/scoreboard/players/display/name/targets/objective/name",
            "minecraft:component",
        ),
        (
            "/scoreboard/players/display/numberformat/targets",
            "minecraft:score_holder",
        ),
        (
            "/scoreboard/players/display/numberformat/targets/objective",
            "minecraft:objective",
        ),
        (
            "/scoreboard/players/display/numberformat/targets/objective/fixed/contents",
            "minecraft:component",
        ),
        (
            "/scoreboard/players/display/numberformat/targets/objective/styled/style",
            "minecraft:style",
        ),
        (
            "/scoreboard/players/enable/targets",
            "minecraft:score_holder",
        ),
        (
            "/scoreboard/players/enable/targets/objective",
            "minecraft:objective",
        ),
        ("/scoreboard/players/get/target", "minecraft:score_holder"),
        (
            "/scoreboard/players/get/target/objective",
            "minecraft:objective",
        ),
        ("/scoreboard/players/list/target", "minecraft:score_holder"),
        (
            "/scoreboard/players/operation/targets",
            "minecraft:score_holder",
        ),
        (
            "/scoreboard/players/operation/targets/targetObjective",
            "minecraft:objective",
        ),
        (
            "/scoreboard/players/operation/targets/targetObjective/operation",
            "minecraft:operation",
        ),
        (
            "/scoreboard/players/operation/targets/targetObjective/operation/source",
            "minecraft:score_holder",
        ),
        (
            "/scoreboard/players/operation/targets/targetObjective/operation/source/sourceObjective",
            "minecraft:objective",
        ),
        (
            "/scoreboard/players/remove/targets",
            "minecraft:score_holder",
        ),
        (
            "/scoreboard/players/remove/targets/objective",
            "minecraft:objective",
        ),
        (
            "/scoreboard/players/remove/targets/objective/score",
            "brigadier:integer",
        ),
        (
            "/scoreboard/players/reset/targets",
            "minecraft:score_holder",
        ),
        (
            "/scoreboard/players/reset/targets/objective",
            "minecraft:objective",
        ),
        ("/scoreboard/players/set/targets", "minecraft:score_holder"),
        (
            "/scoreboard/players/set/targets/objective",
            "minecraft:objective",
        ),
        (
            "/scoreboard/players/set/targets/objective/score",
            "brigadier:integer",
        ),
        ("/team/add/team", "brigadier:string"),
        ("/team/add/team/displayName", "minecraft:component"),
        ("/team/empty/team", "minecraft:team"),
        ("/team/join/team", "minecraft:team"),
        ("/team/join/team/members", "minecraft:score_holder"),
        ("/team/leave/members", "minecraft:score_holder"),
        ("/team/list/team", "minecraft:team"),
        ("/team/modify/team", "minecraft:team"),
        ("/team/modify/team/color/value", "minecraft:team_color"),
        (
            "/team/modify/team/displayName/displayName",
            "minecraft:component",
        ),
        ("/team/modify/team/friendlyFire/allowed", "brigadier:bool"),
        ("/team/modify/team/prefix/prefix", "minecraft:component"),
        (
            "/team/modify/team/seeFriendlyInvisibles/allowed",
            "brigadier:bool",
        ),
        ("/team/modify/team/suffix/suffix", "minecraft:component"),
        ("/team/remove/team", "minecraft:team"),
        ("/bossbar/add/id", "minecraft:resource_location"),
        ("/bossbar/add/id/name", "minecraft:component"),
        ("/bossbar/get/id", "minecraft:resource_location"),
        ("/bossbar/remove/id", "minecraft:resource_location"),
        ("/bossbar/set/id", "minecraft:resource_location"),
        ("/bossbar/set/id/max/max", "brigadier:integer"),
        ("/bossbar/set/id/name/name", "minecraft:component"),
        ("/bossbar/set/id/players/targets", "minecraft:entity"),
        ("/bossbar/set/id/value/value", "brigadier:integer"),
        ("/bossbar/set/id/visible/visible", "brigadier:bool"),
        ("tellraw/targets", "minecraft:entity"),
        ("tellraw/targets/message", "minecraft:component"),
        ("title/targets", "minecraft:entity"),
        ("title/targets/actionbar/title", "minecraft:component"),
        ("title/targets/subtitle/title", "minecraft:component"),
        ("title/targets/times/fadeIn", "minecraft:time"),
        ("title/targets/times/fadeIn/stay", "minecraft:time"),
        ("title/targets/times/fadeIn/stay/fadeOut", "minecraft:time"),
        ("title/targets/title/title", "minecraft:component"),
        ("playsound/sound", "minecraft:resource_location"),
        ("playsound/sound/ambient/targets", "minecraft:entity"),
        ("playsound/sound/ambient/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/ambient/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/ambient/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/ambient/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/block/targets", "minecraft:entity"),
        ("playsound/sound/block/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/block/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/block/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/block/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/hostile/targets", "minecraft:entity"),
        ("playsound/sound/hostile/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/hostile/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/hostile/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/hostile/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/master/targets", "minecraft:entity"),
        ("playsound/sound/master/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/master/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/master/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/master/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/music/targets", "minecraft:entity"),
        ("playsound/sound/music/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/music/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/music/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/music/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/neutral/targets", "minecraft:entity"),
        ("playsound/sound/neutral/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/neutral/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/neutral/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/neutral/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/player/targets", "minecraft:entity"),
        ("playsound/sound/player/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/player/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/player/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/player/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/record/targets", "minecraft:entity"),
        ("playsound/sound/record/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/record/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/record/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/record/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/ui/targets", "minecraft:entity"),
        ("playsound/sound/ui/targets/pos", "minecraft:vec3"),
        ("playsound/sound/ui/targets/pos/volume", "brigadier:float"),
        (
            "playsound/sound/ui/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/ui/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/voice/targets", "minecraft:entity"),
        ("playsound/sound/voice/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/voice/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/voice/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/voice/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("playsound/sound/weather/targets", "minecraft:entity"),
        ("playsound/sound/weather/targets/pos", "minecraft:vec3"),
        (
            "playsound/sound/weather/targets/pos/volume",
            "brigadier:float",
        ),
        (
            "playsound/sound/weather/targets/pos/volume/pitch",
            "brigadier:float",
        ),
        (
            "playsound/sound/weather/targets/pos/volume/pitch/minVolume",
            "brigadier:float",
        ),
        ("particle/name", "minecraft:particle"),
        ("particle/name/pos", "minecraft:vec3"),
        ("particle/name/pos/delta", "minecraft:vec3"),
        ("particle/name/pos/delta/speed", "brigadier:float"),
        ("particle/name/pos/delta/speed/count", "brigadier:integer"),
        (
            "particle/name/pos/delta/speed/count/force/viewers",
            "minecraft:entity",
        ),
        (
            "particle/name/pos/delta/speed/count/normal/viewers",
            "minecraft:entity",
        ),
        ("/op/targets", "minecraft:game_profile"),
        ("/deop/targets", "minecraft:game_profile"),
        ("/ban/targets", "minecraft:game_profile"),
        ("/ban/targets/reason", "minecraft:message"),
        ("/ban-ip/target", "brigadier:string"),
        ("/ban-ip/target/reason", "minecraft:message"),
        ("/pardon/targets", "minecraft:game_profile"),
        ("/pardon-ip/target", "brigadier:string"),
        ("/whitelist/add/targets", "minecraft:game_profile"),
        ("/whitelist/remove/targets", "minecraft:game_profile"),
        ("/setidletimeout/minutes", "brigadier:integer"),
        ("/transfer/hostname", "brigadier:string"),
        ("/transfer/hostname/port", "brigadier:integer"),
        ("/transfer/hostname/port/players", "minecraft:entity"),
    ];

    /// 枚举我们树里七条新命令下的参数节点。
    fn argument_nodes() -> Vec<(String, String)> {
        let graph = &commands().graph;
        let mut out = Vec::new();
        let mut stack: Vec<(usize, String)> = graph
            .node(graph.root())
            .children
            .iter()
            .filter_map(|&child| match &graph.node(child).kind {
                NodeKind::Literal(name)
                    if matches!(
                        name.as_str(),
                        "scoreboard"
                            | "team"
                            | "bossbar"
                            | "tellraw"
                            | "title"
                            | "playsound"
                            | "particle"
                            | "op"
                            | "deop"
                            | "ban"
                            | "ban-ip"
                            | "banlist"
                            | "pardon"
                            | "pardon-ip"
                            | "whitelist"
                            | "stop"
                            | "setidletimeout"
                            | "transfer"
                            | "version"
                    ) =>
                {
                    Some((child, name.clone()))
                }
                _ => None,
            })
            .collect();
        while let Some((id, path)) = stack.pop() {
            let node = graph.node(id);
            for &child in &node.children {
                let kind = &graph.node(child).kind;
                let name = match kind {
                    NodeKind::Literal(name) => name.clone(),
                    NodeKind::Argument { name, .. } => name.clone(),
                    NodeKind::Root => continue,
                };
                let child_path = format!("{path}/{name}");
                if let NodeKind::Argument { kind, .. } = kind {
                    out.push((child_path.clone(), kind.parser_name().to_owned()));
                }
                stack.push((child, child_path));
            }
        }
        out.sort();
        out.dedup();
        out
    }

    #[test]
    fn argument_parsers_match_the_official_tree() {
        let mut expected: Vec<(String, String)> = OFFICIAL_PARSERS
            .iter()
            .map(|(path, parser)| (path.trim_start_matches('/').to_owned(), parser.to_string()))
            .collect();
        expected.sort();
        let actual = argument_nodes();
        let missing: Vec<&(String, String)> = expected
            .iter()
            .filter(|entry| !actual.contains(entry))
            .collect();
        let extra: Vec<&(String, String)> = actual
            .iter()
            .filter(|entry| !expected.contains(entry))
            .collect();
        assert!(missing.is_empty(), "缺或错: {missing:?}");
        assert!(extra.is_empty(), "多或错: {extra:?}");
    }

    /// 服务器管理类根命令，逐节点和官方报告对照（节点类型、解析器、属性、
    /// `executable` 和权限）。另外七条展示/计分板根命令由上面两个测试按
    /// 路径和解析器核对。
    ///
    /// The server administration roots, compared node by node with the official report
    /// (node kind, parser, properties, executable and permissions). The seven other
    /// roots are checked by the path/parser tests above.
    const ADMIN_ROOTS: &[&str] = &[
        "data",
        "kill",
        "ride",
        "summon",
        "op",
        "deop",
        "ban",
        "ban-ip",
        "banlist",
        "pardon",
        "pardon-ip",
        "whitelist",
        "stop",
        "setidletimeout",
        "transfer",
        "version",
        "fetchprofile",
        "test",
    ];

    /// `/data` 整棵树（751 个节点）逐节点和官方报告一致。
    #[test]
    fn data_tree_matches_the_official_node_count() {
        let commands = commands();
        let graph = &commands.graph;
        let root = graph
            .node(graph.root())
            .children
            .iter()
            .copied()
            .find(
                |&node| matches!(&graph.node(node).kind, NodeKind::Literal(name) if name == "data"),
            )
            .expect("data 根存在");
        let mut seen = std::collections::BTreeSet::new();
        let mut stack = vec![root];
        let mut nodes = 0usize;
        while let Some(node) = stack.pop() {
            if !seen.insert(node) {
                continue;
            }
            nodes += 1;
            stack.extend(graph.node(node).children.iter().copied());
            stack.extend(graph.node(node).redirect);
        }
        assert_eq!(nodes, 752, "官方 `/data` 根 + 751 个子节点");
    }

    #[test]
    fn new_roots_match_the_official_report_node_by_node() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/vanilla/generated/reports/commands.json");
        let text = std::fs::read_to_string(&path).unwrap_or_else(|error| {
            panic!("官方命令报告应该已经生成：{}：{error}", path.display())
        });
        let report: serde_json::Value =
            serde_json::from_str(&text).expect("官方命令报告应该是合法 JSON");
        let ours: serde_json::Value =
            serde_json::from_str(&crate::admin::tests::command_tree_json(ADMIN_ROOTS))
                .expect("命令树应该是合法 JSON");
        let expected = report["children"]
            .as_object()
            .expect("报告的根节点应该是对象");
        let actual = ours.as_object().expect("树的根节点应该是对象");
        for root in ADMIN_ROOTS {
            assert_eq!(
                actual.get(*root),
                expected.get(*root),
                "/{root} 的命令树和官方不一致"
            );
        }
    }
}
