//! 一名玩家用得了哪些命令。没有按节点登记权限的命令、也没有权限提供者时全看等级，这里什么都不做。
//! 有的话逐个问一遍插件，结果挂在玩家身上，等级和维度没变、没有 `refresh_commands` 就一直用。
//!
//! Which commands a player may use. Without commands that name permission nodes and without a
//! provider the level alone decides and nothing happens here. Otherwise the plugins are asked once
//! per node and the answers stay with the player until his level or dimension changes or
//! `refresh_commands` drops them.
use super::{Commands, commands, region_commands};
use crate::{inbound::PlayerId, region::Region};
use mc_bamboo_command::{CommandGraph, NodeKind};
use mc_bamboo_core::DimId;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

/// 选择器的权限节点。 / The permission node of entity selectors.
pub(crate) const SELECTOR: &str = "minecraft.command.selector";

/// 有提供者时要问的一条原版命令。 / A vanilla root the provider is asked about.
pub(super) struct Vanilla {
    root: usize,
    key: String,
    /// 命令自己的节点里，等级要求不高于顶层的那些：顶层放行，它们一起放行。
    /// Nodes under it that require no more than the root; they are granted together with it.
    covered: Vec<usize>,
}

/// 原版命令的权限节点和缺省等级，`minecraft.command.<根>`。
/// Vanilla permission nodes with their default levels, `minecraft.command.<root>`.
pub(crate) fn vanilla_nodes() -> impl Iterator<Item = (String, u8)> {
    let graph = &commands().graph;
    let roots = graph.node(graph.root()).children.iter().map(|&root| {
        let node = graph.node(root);
        (key(graph, root), node.requires)
    });
    roots.chain([(
        SELECTOR.to_owned(),
        mc_bamboo_command::permission::GAMEMASTERS,
    )])
}

/// 原版节点的缺省等级。 / The default level of a vanilla node.
pub(crate) fn vanilla_level(key: &str) -> Option<u8> {
    if key == SELECTOR {
        return Some(mc_bamboo_command::permission::GAMEMASTERS);
    }
    let graph = &commands().graph;
    let root = graph.root_literal(key.strip_prefix("minecraft.command.")?)?;
    Some(graph.node(root).requires)
}

fn key(graph: &CommandGraph, root: usize) -> String {
    match &graph.node(root).kind {
        NodeKind::Literal(name) => format!("minecraft.command.{name}"),
        _ => unreachable!("顶层都是字面量"),
    }
}

/// 在原版的树上算一次就够，插件只往后面加节点。
/// Worked out on the vanilla tree; plugins only append nodes.
pub(super) fn vanilla_roots() -> Vec<Vanilla> {
    let graph = &commands().graph;
    let under = |root: usize| {
        let limit = graph.node(root).requires;
        let mut covered = Vec::new();
        let mut left = vec![root];
        while let Some(id) = left.pop() {
            let node = graph.node(id);
            if id != root && node.requires <= limit && node.requires > 0 {
                covered.push(id);
            }
            left.extend(&node.children);
            // 别名（`/tp`）没有自己的参数，用的是目标命令的；重定向到根的（`execute run`）除外。
            // An alias such as `/tp` uses the arguments of its target; `execute run`, which
            // redirects to the root, is not one.
            left.extend(
                node.redirect
                    .filter(|&target| target != graph.root() && id == root),
            );
        }
        covered
    };
    graph
        .node(graph.root())
        .children
        .iter()
        .map(|&root| Vanilla {
            root,
            key: key(graph, root),
            covered: under(root),
        })
        .collect()
}

/// 问出来的结果。 / The answers.
pub(crate) struct Rights {
    level: u8,
    dim: DimId,
    pub graph: CommandGraph,
    /// 逐项的答案，命令树的缓存拿它当键。 / The answers in order; the tree cache is keyed by them.
    pub answers: Vec<u8>,
}

/// 挂在玩家身上的那一份。 / The copy kept with a player.
#[derive(Default)]
pub(crate) struct Kept(Mutex<Option<Arc<Rights>>>);

impl Kept {
    /// 权限变了，下次用到时重问。 / Permissions changed; ask again when next needed.
    pub(crate) fn forget(&mut self) {
        *self.0.get_mut().unwrap_or_else(|error| error.into_inner()) = None;
    }
}

/// 这名玩家问过插件的结果；全看等级时是 `None`。
/// The plugins' answers about this player, or `None` when his level alone decides.
pub(super) fn of(
    region: &Region,
    id: PlayerId,
    level: u8,
    identity: Option<(Uuid, &str)>,
) -> Option<Arc<Rights>> {
    let local = region.plugins.as_ref()?;
    let commands = region_commands(region);
    if commands.node_permissions.is_empty() && commands.vanilla.is_empty() {
        return None;
    }
    let (uuid, name) = identity?;
    // 换过等级的来源（告示牌、奖励函数、`run_command`）只看等级，不是玩家自己的权限。
    // A source with a level of its own (signs, reward functions, `run_command`) is judged by that
    // level alone; it is not the player's own permission.
    if super::source::bound_permission(id).is_some() {
        return None;
    }
    let kept = region.players.get(&id).map(|player| &player.rights.0);
    let fresh = |rights: &Arc<Rights>| rights.level == level && rights.dim == region.dim;
    if let Some(kept) = kept
        && let Some(rights) = kept
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .as_ref()
            .filter(|rights| fresh(rights))
    {
        return Some(rights.clone());
    }
    let subject = crate::plugin::permissions::Subject {
        id,
        uuid,
        name,
        level,
        dim: region.dim,
    };
    let rights = Arc::new(ask(commands, &local.session.hooks, subject));
    if let Some(kept) = kept {
        *kept.lock().unwrap_or_else(|error| error.into_inner()) = Some(rights.clone());
    }
    Some(rights)
}

fn ask(
    commands: &Commands,
    hooks: &mc_bamboo_plugin::HookTable,
    who: crate::plugin::permissions::Subject<'_>,
) -> Rights {
    let mut nodes = BTreeMap::new();
    let mut answers = Vec::new();
    let mut checked = BTreeMap::new();
    for (&node, key) in &commands.node_permissions {
        let allowed = *checked.entry(key.as_str()).or_insert_with(|| {
            let allowed = who.allows(hooks, key);
            answers.push(u8::from(allowed));
            allowed
        });
        nodes.insert(node, allowed);
    }
    let mut selectors = None;
    if !commands.vanilla.is_empty() {
        for entry in &commands.vanilla {
            let answer = who.ask(hooks, &entry.key);
            answers.push(answer.map_or(2, u8::from));
            let Some(allowed) = answer else { continue };
            nodes.insert(entry.root, allowed);
            if allowed {
                nodes.extend(entry.covered.iter().map(|&node| (node, true)));
            }
        }
        selectors = who.ask(hooks, SELECTOR);
    }
    Rights {
        level: who.level,
        dim: who.dim,
        graph: commands.graph.with_rights(nodes, selectors),
        answers,
    }
}

/// 官方 `EntitySelectorParser.allowSelectors`，提供者说了算，没有意见看等级。
/// `level` 不是他自己的（奖励函数、命令方块）时只看 `level`。
///
/// Official `EntitySelectorParser.allowSelectors`: the provider decides and the level stands in
/// when it abstains. A `level` that is not his own (reward functions, command blocks) decides
/// alone.
pub(super) fn may_select(world: &impl super::command_world::Dims, id: PlayerId, level: u8) -> bool {
    let by_level = level >= mc_bamboo_command::permission::GAMEMASTERS;
    let region = world.holder(super::source::Entity::Player(id));
    if region.plugins.is_none() || super::source::bound_permission(id).is_some() {
        return by_level;
    }
    let Some(player) = region.players.get(&id) else {
        return by_level;
    };
    let identity = Some((player.uuid, player.name.as_str()));
    of(region, id, player.permission_level, identity)
        .map_or(by_level, |rights| rights.graph.allows_selectors(level))
}
