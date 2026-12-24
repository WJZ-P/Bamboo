use mc_bamboo_command::{ArgumentType, ParsedCommand, StringKind, Value};
use mc_bamboo_core::BlockPos;
use mc_bamboo_plugin::{Argument, ArgumentValue, CommandNode, HookTable, abi};

use super::{
    Action, CommandWorld, Commands, PluginRoot, catalog,
    command_world::Dims,
    feedback::{CommandFail, fail},
    region_commands, select, source,
};
use crate::inbound::PlayerId;

pub(super) fn build(hooks: &HookTable) -> Commands {
    let mut commands = catalog::build();
    if hooks.provider_abstains() {
        commands.vanilla = super::rights::vanilla_roots();
    }
    if let Some(root) = root(&mut commands, "plugins", 0, PluginRoot::default()) {
        action(&mut commands, root, Action::Plugin(None));
    }
    // 原版那条改名在先，短名就空出来给声明过的那个插件；别的插件登记的同名命令只留全名。
    // Vanilla roots are renamed first, which frees the short names for the plugins that asked;
    // the same command of another plugin only keeps its full name.
    let mut reserved = Reserved::new();
    for (name, plugin) in hooks.overridden() {
        if commands.graph.rename_root(name) {
            tracing::info!(
                command = name,
                plugin = hooks.plugins()[plugin].id(),
                "a plugin took over this command; the vanilla one is minecraft:{name}"
            );
        }
        reserved.insert(name, plugin);
    }
    // 带插件名的写法先全部登记，再轮到短名。短名里也能有冒号，叫 `a:b` 的抢不走插件 `a` 的 `b`。
    // Every `plugin:command` goes in before the short names. Those may hold a colon too, and one
    // called `a:b` must not take the place of `b` from plugin `a`.
    for reserved in [None, Some(&reserved)] {
        for plugin in 0..hooks.plugins().len() {
            for (index, legacy) in hooks
                .commands()
                .iter()
                .enumerate()
                .filter(|(_, c)| c.plugin == plugin)
            {
                let need = (legacy.level, false);
                let Some(root) =
                    add_root(&mut commands, hooks, plugin, &legacy.name, reserved, need)
                else {
                    continue;
                };
                let arg = commands.graph.argument(
                    root,
                    "arguments",
                    ArgumentType::String(StringKind::Greedy),
                    legacy.level,
                );
                action(&mut commands, root, Action::Plugin(Some(index)));
                action(&mut commands, arg, Action::Plugin(Some(index)));
            }
            for (tree_index, tree) in hooks
                .command_trees()
                .iter()
                .enumerate()
                .filter(|(_, t)| t.plugin == plugin)
            {
                let head = &tree.nodes[0];
                let numeric = |node: &CommandNode| {
                    node.permission.as_deref().map_or(node.level, |key| {
                        hooks.permission_level(key).unwrap_or(u8::MAX)
                    })
                };
                let need = (numeric(head), tree.world);
                let Some(root) = add_root(&mut commands, hooks, plugin, &head.name, reserved, need)
                else {
                    continue;
                };
                let mut ids = Vec::with_capacity(tree.nodes.len());
                for (index, node) in tree.nodes.iter().enumerate() {
                    let id =
                        match node.parent {
                            None => root,
                            Some(parent) if node.kind == abi::ARG_LITERAL => commands
                                .graph
                                .literal(ids[parent], &node.name, numeric(node)),
                            Some(parent) => commands.graph.argument(
                                ids[parent],
                                &node.name,
                                parser(node),
                                numeric(node),
                            ),
                        };
                    if let Some(name) = &node.permission {
                        commands.node_permissions.insert(id, name.clone());
                    }
                    if node.execute.is_some() {
                        action(&mut commands, id, Action::PluginTree(tree_index, index));
                    }
                    if node.suggest.is_some() {
                        commands.graph.suggest_with_plugin(id, tree_index, index);
                    }
                    ids.push(id);
                }
            }
        }
    }
    commands
}

/// 插件占下的原版短名，值是装载序。
/// Vanilla short names taken over by plugins, with the load index of each owner.
type Reserved<'a> = std::collections::BTreeMap<&'a str, usize>;

/// 登记插件命令的一种写法：`插件:命令`，或者给了 `reserved` 时的短名。短名先到先得，官方的命令
/// 最先，被插件占下的只归它；轮不到时写明谁占着、该怎么叫。
///
/// Register one form of a plugin command: `plugin:command`, or its short name when `reserved` is
/// given. Short names go to whoever comes first, vanilla before any plugin, and one taken over
/// only to its owner; when one is not to be had the log names its owner and the form that works.
fn add_root(
    commands: &mut Commands,
    hooks: &HookTable,
    plugin: usize,
    name: &str,
    reserved: Option<&Reserved<'_>>,
    (level, world): (u8, bool),
) -> Option<usize> {
    let id = |plugin: usize| hooks.plugins()[plugin].id();
    let qualified = format!("{}:{name}", id(plugin));
    let entry = PluginRoot {
        plugin: Some(plugin),
        world,
    };
    let Some(reserved) = reserved else {
        return root(commands, &qualified, level, entry);
    };
    let other = reserved.get(name).copied().filter(|&owner| owner != plugin);
    let added = match other {
        Some(_) => None,
        None => root(commands, name, level, entry),
    };
    if added.is_none() {
        let owner = other.map(id).unwrap_or_else(|| {
            commands
                .plugin_roots
                .get(name)
                .map_or("minecraft", |root| root.plugin.map_or("bamboo", id))
        });
        tracing::warn!(
            plugin = id(plugin),
            command = name,
            owner,
            "another command already has this name; use /{qualified} instead"
        );
    }
    added
}

fn root(commands: &mut Commands, name: &str, level: u8, entry: PluginRoot) -> Option<usize> {
    if commands.graph.root_literal(name).is_some() {
        return None;
    }
    commands.plugin_roots.insert(name.to_owned(), entry);
    Some(commands.graph.literal(0, name, level))
}

fn action(commands: &mut Commands, id: usize, action: Action) {
    commands.graph.executable(id);
    commands
        .actions
        .resize(commands.actions.len().max(id + 1), None);
    commands
        .rules
        .resize(commands.rules.len().max(id + 1), None);
    commands.actions[id] = Some(action);
}

fn parser(node: &CommandNode) -> ArgumentType {
    let min = f64::from_bits(node.min as u64);
    let max = f64::from_bits(node.max as u64);
    match node.kind {
        abi::ARG_BOOL => ArgumentType::Bool,
        abi::ARG_INTEGER => ArgumentType::Integer {
            min: node.min as i32,
            max: node.max as i32,
        },
        abi::ARG_LONG => ArgumentType::Long {
            min: node.min,
            max: node.max,
        },
        abi::ARG_FLOAT => ArgumentType::Float {
            min: min as f32,
            max: max as f32,
        },
        abi::ARG_DOUBLE => ArgumentType::Double { min, max },
        abi::ARG_WORD => ArgumentType::String(StringKind::SingleWord),
        abi::ARG_QUOTED => ArgumentType::String(StringKind::Quotable),
        abi::ARG_GREEDY => ArgumentType::String(StringKind::Greedy),
        abi::ARG_BLOCK_POS => ArgumentType::BlockPos,
        abi::ARG_VEC3 => ArgumentType::Vec3,
        abi::ARG_ENTITY | abi::ARG_PLAYER => ArgumentType::Entity {
            single: node.flags & abi::SELECT_SINGLE != 0,
            players_only: node.kind == abi::ARG_PLAYER,
        },
        abi::ARG_IDENTIFIER => ArgumentType::ResourceLocation,
        _ => unreachable!("登记时已经校验参数类型"),
    }
}

pub(super) fn execute(
    world: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
    tree: usize,
    node: usize,
) -> Result<(), CommandFail> {
    let session = world
        .plugins
        .as_ref()
        .ok_or_else(|| fail("command.failed"))?
        .session
        .clone();
    let level = source::level(world, id);
    let home = world.holder(select::Target::Player(id));
    // 换过等级的来源（告示牌、奖励函数、`run_command`）只看等级，不是玩家自己的权限。
    // A source with a level of its own (signs, reward functions, `run_command`) is judged by that
    // level alone; it is not the player's own permission.
    let own = source::bound_permission(id).is_none();
    let (source, dim) = (home.players.get(&id).filter(|_| own), home.dim);
    let nodes = &session.hooks.command_trees()[tree].nodes;
    let mut check = Some(node);
    while let Some(index) = check {
        let entry = &nodes[index];
        if let Some(key) = &entry.permission {
            let allowed = match source {
                Some(player) => crate::plugin::permissions::Subject {
                    level,
                    ..crate::plugin::permissions::Subject::of(player, dim)
                }
                .allows(&session.hooks, key),
                None => session
                    .hooks
                    .permission_level(key)
                    .is_some_and(|min| level >= min),
            };
            if !allowed {
                return Err(fail("command.unknown.command"));
            }
        }
        check = entry.parent;
    }
    let args = arguments(world, id, level, &parsed.arguments, |name| {
        argument_kind(&session.hooks, tree, node, name)
    })?;
    let sender = crate::plugin::typist(world, id);
    let mut status = abi::Status::OK;
    crate::plugin::during_command(id, || {
        if session.hooks.command_trees()[tree].world {
            let effects = crate::plugin::with_world(world, |ctx| {
                status = session.hooks.parsed_command(tree, node, sender, &args, ctx);
            });
            world.plugins.as_ref().unwrap().bridge.append(effects);
        } else {
            crate::plugin::scoped(world, |_, ctx, _| {
                status = session.hooks.parsed_command(tree, node, sender, &args, ctx);
            });
        }
    });
    crate::plugin::command_result(status)
}

pub(super) fn arguments(
    world: &impl Dims,
    id: PlayerId,
    level: u8,
    values: &[(String, Value)],
    kind_of: impl Fn(&str) -> u8,
) -> Result<Vec<Argument>, CommandFail> {
    let source = source::of(world, id);
    values
        .iter()
        .map(|(name, value)| {
            let (kind, value) = match value {
                Value::Bool(v) => (abi::ARG_BOOL, ArgumentValue::Integer(i64::from(*v))),
                Value::Integer(v) => (abi::ARG_INTEGER, ArgumentValue::Integer(i64::from(*v))),
                Value::Long(v) => (abi::ARG_LONG, ArgumentValue::Integer(*v)),
                Value::Float(v) => (abi::ARG_FLOAT, ArgumentValue::Number(f64::from(*v))),
                Value::Double(v) => (abi::ARG_DOUBLE, ArgumentValue::Number(*v)),
                Value::String(v) => (abi::ARG_WORD, ArgumentValue::Text(v.clone())),
                Value::BlockPos(coords) | Value::Vec3(coords) => {
                    let mut pos = source::position(*coords, source);
                    let kind = if matches!(value, Value::BlockPos(_)) {
                        let block = BlockPos::containing(pos);
                        pos = mc_bamboo_core::Vec3::new(
                            f64::from(block.x),
                            f64::from(block.y),
                            f64::from(block.z),
                        );
                        abi::ARG_BLOCK_POS
                    } else {
                        abi::ARG_VEC3
                    };
                    let dim = source.dim.unwrap_or_else(|| world.here_dim());
                    (
                        kind,
                        ArgumentValue::Position(abi::Location {
                            dimension: dim.index() as u64,
                            x: pos.x,
                            y: pos.y,
                            z: pos.z,
                        }),
                    )
                }
                Value::Entity(selector) => {
                    let mut selected = select::targets(world, id, level, selector)?;
                    if kind_of(name) == abi::ARG_PLAYER {
                        selected.retain(|target| matches!(target, select::Target::Player(_)));
                        if selected.is_empty() {
                            return Err(fail("argument.entity.notfound.player"));
                        }
                    }
                    let kind = kind_of(name);
                    (
                        kind,
                        ArgumentValue::Targets(
                            selected
                                .into_iter()
                                .map(|target| {
                                    let (identity, dim, flags) = match target {
                                        select::Target::Player(id) => {
                                            (id, world.player_dim(id), abi::TARGET_PLAYER)
                                        }
                                        select::Target::World(uid) => {
                                            (PlayerId(uid), world.holder(target).dim, 0)
                                        }
                                    };
                                    abi::CommandTarget {
                                        handle: crate::plugin::handle(identity),
                                        dimension: dim.index() as u64,
                                        flags,
                                    }
                                })
                                .collect(),
                        ),
                    )
                }
                _ => return Err(fail("command.failed")),
            };
            Ok(Argument {
                name: name.clone(),
                kind,
                value,
            })
        })
        .collect()
}

pub(super) fn scope(
    region: &crate::region::Region,
    line: &str,
    player: PlayerId,
    level: u8,
) -> Option<bool> {
    let commands = region_commands(region);
    let name = line.split_whitespace().next()?;
    let whole = commands.plugin_roots.get(name)?.world;
    Some(
        whole
            && region
                .global
                .data
                .with_parser(|| super::player_graph(region, player, level).parse(line, level))
                .is_ok(),
    )
}

pub(super) fn argument_kind(hooks: &HookTable, tree: usize, node: usize, name: &str) -> u8 {
    let mut node = Some(node);
    let nodes = &hooks.command_trees()[tree].nodes;
    while let Some(index) = node {
        let entry = &nodes[index];
        if entry.kind != abi::ARG_LITERAL && entry.name == name {
            return entry.kind;
        }
        node = entry.parent;
    }
    abi::ARG_ENTITY
}
