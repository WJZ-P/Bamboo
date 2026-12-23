//! 游戏模式、聊天、名单、踢人和帮助。
//!
//! Game mode, chat, the player list, kicking, and help.

use mc_bamboo_blocks::BlockState;
use mc_bamboo_command::{EntitySelector, GameMode as CommandMode, Message, ParsedCommand, Value};
use mc_bamboo_core::BlockPos;
use mc_bamboo_protocol::{
    packet::play::{ChatVisibility, DisguisedChat, GameEvent, GameMode},
    text::{Component, TranslateArg},
};

use crate::{
    command::{
        feedback::{self, CommandFail, fail},
        select, source,
    },
    global::Global,
    global_port::{GlobalEffect, GlobalPort},
    inbound::PlayerId,
    player::Player,
    region::Region,
};

use crate::command::CommandWorld;
use mc_bamboo_data::world_registries::{ChatKey, chat_type_id};

pub(crate) fn gamemode(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let mode = parsed
        .get("gamemode")
        .and_then(Value::as_game_mode)
        .ok_or_else(|| fail("command.failed"))?;
    let level = level_of(region, id);
    let targets = if let Some(selector) = parsed.get("target").and_then(Value::as_entity) {
        select::players(region, id, level, selector)?
    } else {
        vec![id]
    };
    let protocol = protocol_mode(mode);
    let mut changed = 0;
    for target in targets {
        // 在目标玩家自己所在的那一份里切模式（读他脚下的方块、发 Tab 名单）。
        // Switch the mode in the target's own share (the block under them, the tab list).
        let region = region.region_of(select::Target::Player(target));
        if apply_mode(port, region, id, target, mode, protocol) {
            changed += 1;
        }
    }
    // 官方 `GameModeCommand.setMode` 返回真正切换了模式的玩家数。
    // Official `GameModeCommand.setMode` returns how many players actually changed mode.
    feedback::set_result(changed);
    Ok(())
}

pub(crate) fn say(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let raw = required_message(parsed, "message")?;
    let rendered = render(region, id, raw)?;
    publish_command_chat(
        region,
        id,
        "message",
        &rendered,
        chat_type_id(ChatKey::SayCommand),
        None,
    );
    Ok(())
}

pub(crate) fn me(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let raw = required_message(parsed, "action")?;
    let rendered = render(region, id, raw)?;
    publish_command_chat(
        region,
        id,
        "action",
        &rendered,
        chat_type_id(ChatKey::EmoteCommand),
        None,
    );
    Ok(())
}

pub(crate) fn msg(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let selector = required_players(parsed, "targets")?;
    let targets = select::players(region, id, level_of(region, id), selector)?;
    let raw = required_message(parsed, "message")?;
    let rendered = render(region, id, raw)?;
    // 官方 `MsgCommand.sendMessage` 返回目标数。
    // Official `MsgCommand.sendMessage` returns the number of targets.
    feedback::set_count(targets.len());
    let source_name = player_name(region, id);
    let sender = Component::text(source_name);
    let signed = crate::secure_chat::take_argument(region, id, "message");
    let unsigned = signed.as_ref().and_then(|message| {
        (message.content != rendered).then(|| Component::text(rendered.clone()))
    });
    for target in targets {
        let target_name = Component::text(player_name(region, target));
        deliver_one(
            region,
            id,
            signed.as_ref(),
            &DirectChat {
                rendered: &rendered,
                unsigned: unsigned.as_ref(),
                chat_type: chat_type_id(ChatKey::MsgCommandOutgoing),
                name: &sender,
                target: Some(&target_name),
            },
        );
        deliver_one(
            region,
            target,
            signed.as_ref(),
            &DirectChat {
                rendered: &rendered,
                unsigned: unsigned.as_ref(),
                chat_type: chat_type_id(ChatKey::MsgCommandIncoming),
                name: &sender,
                target: None,
            },
        );
    }
    Ok(())
}

/// 官方 `TeamMsgCommand`：来源实体所在队伍的全部在线玩家（加上来源自己）各收一条
/// `team_msg_command_incoming`，来源玩家自己收 `outgoing`；目标名是带「点击补全 `/teammsg`」
/// 样式的队伍显示名。来源不在队伍里报 `commands.teammsg.failed.noteam`，返回收件人数。
///
/// Official `TeamMsgCommand`: every online player of the source entity's team (plus the
/// source itself) receives `team_msg_command_incoming`, the source player `outgoing`; the
/// target name is the team display name styled to suggest `/teammsg`. A source outside any
/// team fails with `commands.teammsg.failed.noteam`; the result is the recipient count.
pub(crate) fn teammsg(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let entity = source::entity_or_exception(source::of(region, id))?;
    let board = std::sync::Arc::clone(&region.global.scoreboard);
    let holder = match entity {
        select::Target::Player(player) => region.players.get(&player).map(|p| p.name.clone()),
        select::Target::World(uid) => region
            .entities
            .public_at(uid)
            .map(crate::scoreboard::entity_holder),
    };
    let Some(team) = holder.as_deref().and_then(|holder| board.team_of(holder)) else {
        return Err(fail("commands.teammsg.failed.noteam"));
    };
    // `PlayerList.getPlayers()` 里是来源自己或者 `getTeam()` 是同一支队伍的玩家。
    // Players from `PlayerList.getPlayers()` that are the source or share its `getTeam()`.
    let recipients: Vec<PlayerId> = region
        .players
        .iter()
        .filter(|(player, data)| {
            entity == select::Target::Player(**player) || board.team_of(&data.name) == Some(team)
        })
        .map(|(player, _)| *player)
        .collect();
    if !recipients.is_empty() {
        let raw = required_message(parsed, "message")?;
        let rendered = render(region, id, raw)?;
        let team_name = board
            .formatted_team(team)
            .unwrap_or_else(|| Component::text(team))
            .hover_show_text(Component::translate("chat.type.team.hover", []))
            .suggest_command("/teammsg");
        // `ChatType.bind(key, source)`：名字是 `CommandSourceStack.getDisplayName()`。
        // `ChatType.bind(key, source)`: the name is `CommandSourceStack.getDisplayName()`.
        let sender = match entity {
            select::Target::Player(player) => region.players.get(&player).map_or_else(
                || Component::text(""),
                |data| {
                    crate::player_death::player_display_name(
                        &board,
                        &data.name,
                        *data.uuid.as_bytes(),
                    )
                },
            ),
            select::Target::World(_) => {
                source::display_name(region, entity).unwrap_or_else(|| Component::text(""))
            }
        };
        let signed = crate::secure_chat::take_argument(region, id, "message");
        let unsigned = signed.as_ref().and_then(|message| {
            (message.content != rendered).then(|| Component::text(rendered.clone()))
        });
        for &recipient in &recipients {
            let chat_type = if entity == select::Target::Player(recipient) {
                chat_type_id(ChatKey::TeamMsgCommandOutgoing)
            } else {
                chat_type_id(ChatKey::TeamMsgCommandIncoming)
            };
            deliver_one(
                region,
                recipient,
                signed.as_ref(),
                &DirectChat {
                    rendered: &rendered,
                    unsigned: unsigned.as_ref(),
                    chat_type,
                    name: &sender,
                    target: Some(&team_name),
                },
            );
        }
    }
    feedback::set_result(i32::try_from(recipients.len()).unwrap_or(i32::MAX));
    Ok(())
}

pub(crate) fn list(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let region: &mut Region = region;
    let _ = global;
    // `list` 只有字面量节点，`list uuids` 多一个。
    //
    // `list` is one literal node. `list uuids` adds a second.
    let uuids = parsed.nodes.len() >= 2;
    let entries: Vec<Component> = region
        .players
        .values()
        .map(|player| {
            if uuids {
                Component::translate(
                    "commands.list.nameAndId",
                    [
                        TranslateArg::from(player.name.as_str()),
                        player.uuid.to_string().into(),
                    ],
                )
            } else {
                Component::text(player.name.clone())
            }
        })
        .collect();
    feedback::success(
        region,
        id,
        Component::translate(
            "commands.list.players",
            [
                TranslateArg::from(region.players.len() as i32),
                region.max_players().into(),
                format_list(&entries).into(),
            ],
        ),
        false,
    );
    // 官方 `ListPlayersCommand.format` 返回在线玩家数。
    // Official `ListPlayersCommand.format` returns the online player count.
    feedback::set_count(region.players.len());
    Ok(())
}

pub(crate) fn kick(
    port: &mut GlobalPort<'_>,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = port;
    let selector = required_players(parsed, "targets")?;
    let targets = select::players(region, id, level_of(region, id), selector)?;
    let reason = if let Some(message) = parsed.get("reason").and_then(Value::as_message) {
        Component::text(render(region, id, message)?)
    } else {
        Component::translate("multiplayer.disconnect.kicked", [])
    };
    // 官方 `kickPlayers` 返回踢掉的人数（专用服务器没有单人游戏的房主可跳过）。
    // Official `kickPlayers` returns how many players were kicked (a dedicated server has
    // no singleplayer owner to skip).
    feedback::set_count(targets.len());
    for target in targets {
        let name = Component::text(player_name(region, target));
        region.links.kick(target, &reason);
        feedback::success(
            region,
            id,
            Component::translate(
                "commands.kick.success",
                [name.into(), reason.clone().into()],
            ),
            true,
        );
    }
    Ok(())
}

pub(crate) fn help(
    global: &mut Global,
    region: &mut CommandWorld<'_>,
    id: PlayerId,
    parsed: &ParsedCommand,
) -> Result<(), CommandFail> {
    let _ = global;
    let level = level_of(region, id);
    let graph = &crate::command::commands().graph;
    let (node, prefix) = if let Some(command) = parsed.get("command").and_then(Value::as_str) {
        let Some(node) = graph.parse_last_node(command, level) else {
            return Err(fail("commands.help.failed"));
        };
        (node, format!("/{command} "))
    } else {
        (graph.root(), "/".to_owned())
    };
    let usage = graph.smart_usage(node, level);
    // 官方 `HelpCommand` 返回 `getSmartUsage` 的条数。
    // Official `HelpCommand` returns the number of `getSmartUsage` entries.
    feedback::set_count(usage.len());
    for line in usage {
        feedback::success(
            region,
            id,
            Component::text(format!("{prefix}{line}")),
            false,
        );
    }
    Ok(())
}

/// `GameModeCommand.setGameMode`：F3+N / F3+F4 发来的模式。模式没变时没有消息。
///
/// `GameModeCommand.setGameMode` for the mode from F3+N / F3+F4. An unchanged mode sends nothing.
pub(crate) fn change_own_mode(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    id: PlayerId,
    protocol: GameMode,
) {
    let mode = match protocol {
        GameMode::Survival => CommandMode::Survival,
        GameMode::Creative => CommandMode::Creative,
        GameMode::Adventure => CommandMode::Adventure,
        GameMode::Spectator => CommandMode::Spectator,
    };
    apply_mode(port, region, id, id, mode, protocol);
}

/// 切换一名玩家的游戏模式（官方 `GameModeCommand.setGameMode`），模式没变时什么都不做，
/// 返回假。
///
/// Switch one player's game mode (official `GameModeCommand.setGameMode`); nothing happens
/// and false is returned when the mode is already the same.
pub(crate) fn apply_mode(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    source: PlayerId,
    target: PlayerId,
    mode: CommandMode,
    protocol: GameMode,
) -> bool {
    if !set_mode(region, target, protocol) {
        return false;
    }
    // Tab 名单是全局的：经端口交给主控（直接实现下当场广播，和以前同一位置）。
    // The tab list is global: hand it to the master through the port (the
    // direct implementation broadcasts right here, as before).
    port.submit(
        region,
        GlobalEffect::GameMode {
            player: target,
            mode: protocol,
        },
    );
    let mode_name = Component::translate(format!("gameMode.{}", mode.name()), []);
    if source == target {
        feedback::success(
            region,
            source,
            Component::translate("commands.gamemode.success.self", [mode_name.into()]),
            true,
        );
    } else {
        // `GameModeCommand.logGamemodeChange`：给目标的 `gameMode.changed` 受
        // `GameRules.SEND_COMMAND_FEEDBACK` 限制。
        //
        // `GameModeCommand.logGamemodeChange`: the target's `gameMode.changed` is gated by
        // `GameRules.SEND_COMMAND_FEEDBACK`.
        if region.global.send_command_feedback {
            let changed = Component::translate("gameMode.changed", [mode_name.clone().into()]);
            // `GameModeCommand.logGamemodeChange` 走 `ServerPlayer.sendSystemMessage`。
            //
            // `GameModeCommand.logGamemodeChange` goes through `ServerPlayer.sendSystemMessage`.
            crate::chat::send_system_message(region, target, &changed, false);
        }
        feedback::success(
            region,
            source,
            Component::translate(
                "commands.gamemode.success.other",
                [
                    Component::text(region.players[&target].name.clone()).into(),
                    mode_name.into(),
                ],
            ),
            true,
        );
    }
    true
}

/// 切换本地玩家的模式及能力。 / Change the local player's mode and abilities.
pub(crate) fn set_mode(region: &mut Region, target: PlayerId, protocol: GameMode) -> bool {
    let (near, was_flying) = {
        let Some(player) = region.players.get(&target) else {
            return false;
        };
        if player.game_mode == protocol {
            return false;
        }
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::CHANGE_GAME_MODE) != 0
            && crate::plugin::change_mode(
                &mut region.plugins,
                region.global.time.0,
                player,
                protocol as u8,
            )
        {
            return false;
        }
        (near_ground(&region.chunks, player), player.sync.flying)
    };
    let flying = match protocol {
        GameMode::Spectator => true,
        GameMode::Creative => was_flying && !near,
        GameMode::Survival | GameMode::Adventure => false,
    };
    let Some(player) = region.players.get_mut(&target) else {
        return false;
    };
    player.previous_game_mode = Some(player.game_mode);
    player.game_mode = protocol;
    player.publish_anger_target(&region.entities);
    if protocol == GameMode::Creative {
        player.carried_save.reset_impulse_context();
    }
    player.sync.flying = flying;
    let abilities = player.abilities();
    // 官方 `setGameMode` 先 `onUpdateAbilities`，再发 `CHANGE_GAME_MODE`，然后再发一次能力。
    //
    // Official `setGameMode` calls `onUpdateAbilities`, then `CHANGE_GAME_MODE`, then abilities again.
    region.links.send(target, &abilities);
    region.links.send(
        target,
        &GameEvent {
            event: GameEvent::CHANGE_GAME_MODE,
            param: protocol as u8 as f32,
        },
    );
    // `ServerPlayer.setGameMode`：发完 `CHANGE_GAME_MODE`，除了旁观模式都 `setCamera(this)`，
    // 然后才 `onUpdateAbilities`。
    // `ServerPlayer.setGameMode`: after `CHANGE_GAME_MODE`, every mode but spectator calls
    // `setCamera(this)` before `onUpdateAbilities`.
    if protocol != GameMode::Spectator {
        crate::camera::set_camera(region, target, None);
    } else {
        // `ServerPlayer.setGameMode`：切到旁观模式时先 `stopRiding()`（下车、位置同步），
        // 再 `stopUsingItem()`。
        // `ServerPlayer.setGameMode`: switching to spectator calls `stopRiding()` (getting off
        // with its position sync), then `stopUsingItem()`.
        crate::riding::stop_riding(region, target);
        crate::player_consume::stop_using_item(region, target);
    }
    region.links.send(target, &abilities);
    // 切模式后按新游戏模式重建属性（创造模式触及距离），立即同步变化的脏属性。
    // Rebuild attributes for the new game mode and immediately sync dirty changes.
    crate::player_attributes::sync_after_mode_change(region, target);
    true
}

/// 官方 `Entity.isInRangeOfGround` 的近似：已经着地，或者脚下一格不是空气。
///
/// An approximation of official `Entity.isInRangeOfGround`: already on the ground, or the
/// block under the feet is not air.
fn near_ground(chunks: &mc_bamboo_world::store::ChunkStore, player: &Player) -> bool {
    if player.on_ground {
        return true;
    }
    let below = BlockPos::containing(player.position()).below();
    chunks
        .block(below)
        .is_some_and(|state| !BlockState(state).is_air())
}

fn render(
    region: &impl crate::command::command_world::Dims,
    source: PlayerId,
    message: &Message,
) -> Result<String, CommandFail> {
    if message.parts.is_empty() {
        return Ok(message.text.clone());
    }
    let chars: Vec<char> = message.text.chars().collect();
    let mut text = String::new();
    let mut cursor = 0;
    let level = level_of(region, source);
    for part in &message.parts {
        let start = part.start.min(chars.len());
        if start > cursor {
            text.extend(chars[cursor..start].iter().copied());
        }
        let ids = select::mention(region, source, level, &part.selector)?;
        let names: Vec<String> = ids
            .iter()
            .map(|id| {
                player_name(
                    region.holder(crate::command::select::Target::Player(*id)),
                    *id,
                )
            })
            .collect();
        text.push_str(&names.join(", "));
        cursor = part.end.min(chars.len());
    }
    if cursor < chars.len() {
        text.extend(chars[cursor..].iter().copied());
    }
    Ok(text)
}

/// `/say` 和 `/me`。发送者不是全零 UUID 时发 `player_chat`，否则发 `disguised_chat`。
///
/// `/say` and `/me`. A sender other than the nil UUID goes out as `player_chat`.
/// A nil sender goes out as `disguised_chat`.
fn publish_command_chat(
    region: &mut Region,
    sender: PlayerId,
    argument: &str,
    rendered: &str,
    chat_type: i32,
    target: Option<&Component>,
) {
    let signed = crate::secure_chat::take_argument(region, sender, argument);
    let speaker = player_name(region, sender);
    let trusted = signed
        .as_ref()
        .is_some_and(|message| message.is_trusted(region.now_millis()));
    crate::chat::log_player_broadcast(trusted, chat_type, &speaker, rendered);
    let name = Component::text(speaker);
    let unsigned = signed
        .as_ref()
        .filter(|message| message.content != rendered)
        .map(|_| Component::text(rendered));
    if let Some(message) = signed.as_ref().filter(|message| !message.sender.is_nil()) {
        crate::secure_chat::broadcast_signed(
            region,
            message,
            chat_type,
            &name,
            target,
            unsigned.as_ref(),
        );
        return;
    }
    let message = Component::text(rendered);
    broadcast_chat(region, sender, &message, chat_type, target);
}

fn broadcast_chat(
    region: &mut Region,
    sender: PlayerId,
    message: &Component,
    chat_type: i32,
    target: Option<&Component>,
) {
    let name = if crate::base_command_block::tracks_output(sender).is_some() {
        crate::base_command_block::display_name(region, sender)
    } else {
        Component::text(player_name(region, sender))
    };
    // 官方断开时立刻把玩家移出名单，Bamboo 要等 `Leave`，所以这里跳过链路已关的玩家。
    //
    // Official servers remove a player from the list as soon as it disconnects; Bamboo waits
    // for `Leave`, so players with a closed link are skipped here.
    let links = &region.links;
    let ids: Vec<PlayerId> = region
        .players
        .iter()
        .filter(|(id, player)| {
            player.client.chat_visibility == ChatVisibility::Full && links.is_open(**id)
        })
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        region.links.send(
            id,
            &DisguisedChat {
                message,
                chat_type,
                name: &name,
                target_name: target,
            },
        );
    }
    // 不在主控手里的岛或片尾表中的接收者：按同样的聊天可见性条件投递。
    // Receivers on away islands or in the credits table: deliver under the
    // same chat-visibility filter.
    region.links.fan_out(|| {
        let message = message.clone();
        let name = name.clone();
        let target = target.cloned();
        std::sync::Arc::new(move |region: &mut Region| {
            let links = &region.links;
            let ids: Vec<PlayerId> = region
                .players
                .iter()
                .filter(|(id, player)| {
                    player.client.chat_visibility == ChatVisibility::Full && links.is_open(**id)
                })
                .map(|(id, _)| *id)
                .collect();
            for id in ids {
                region.links.send(
                    id,
                    &DisguisedChat {
                        message: &message,
                        chat_type,
                        name: &name,
                        target_name: target.as_ref(),
                    },
                );
            }
        })
    });
}

/// 界面用的：以服务器的名义对这几个人说一句，和 `/say` 一样。关了聊天的人收不到，返回几个人
/// 收到。
///
/// For the admin UI: the server says something to these players, like `/say`. Whoever turned the
/// chat off gets nothing; returns how many did get it.
pub(crate) fn server_says(region: &mut Region, targets: &[PlayerId], text: &Component) -> usize {
    let name = Component::text(player_name(region, super::console::SOURCE));
    let chat_type = chat_type_id(ChatKey::SayCommand);
    let mut reached = 0;
    for &to in targets {
        if can_chat(region, to) {
            send_chat(region, to, text, chat_type, &name, None);
            reached += 1;
        }
    }
    reached
}

/// 界面用的：服务器给一个人发悄悄话，和控制台的 `/msg` 一样。
/// For the admin UI: a private message from the server, like `/msg` from the console.
pub(crate) fn whisper(region: &mut Region, to: PlayerId, text: &str) {
    let name = Component::text(player_name(region, super::console::SOURCE));
    if can_chat(region, to) {
        let chat_type = chat_type_id(ChatKey::MsgCommandIncoming);
        send_chat(region, to, &Component::text(text), chat_type, &name, None);
    }
}

/// 界面用的：换一个人的模式，反馈和 `/gamemode` 一样。
/// For the admin UI: change someone's game mode, with the feedback of `/gamemode`.
pub(crate) fn switch_mode(
    global: &mut Global,
    region: &mut Region,
    source: PlayerId,
    target: PlayerId,
    mode: GameMode,
) {
    let command = match mode {
        GameMode::Survival => CommandMode::Survival,
        GameMode::Creative => CommandMode::Creative,
        GameMode::Adventure => CommandMode::Adventure,
        GameMode::Spectator => CommandMode::Spectator,
    };
    let mut port = GlobalPort::Direct(global);
    apply_mode(&mut port, region, source, target, command, mode);
}

fn can_chat(region: &Region, id: PlayerId) -> bool {
    let player = region.players.get(&id);
    player.is_some_and(|player| player.client.chat_visibility == ChatVisibility::Full)
}

struct DirectChat<'a> {
    rendered: &'a str,
    unsigned: Option<&'a Component>,
    chat_type: i32,
    name: &'a Component,
    target: Option<&'a Component>,
}

fn deliver_one(
    region: &mut Region,
    to: PlayerId,
    signed: Option<&crate::secure_chat::SignedMessage>,
    chat: &DirectChat<'_>,
) {
    if let Some(message) = signed.filter(|message| !message.sender.is_nil()) {
        crate::secure_chat::send_signed_to(
            region,
            to,
            message,
            chat.chat_type,
            chat.name,
            chat.target,
            chat.unsigned,
        );
        return;
    }
    if !can_chat(region, to) {
        return;
    }
    let message = Component::text(chat.rendered);
    send_chat(region, to, &message, chat.chat_type, chat.name, chat.target);
}

fn send_chat(
    region: &mut Region,
    to: PlayerId,
    message: &Component,
    chat_type: i32,
    name: &Component,
    target: Option<&Component>,
) {
    region.links.send(
        to,
        &DisguisedChat {
            message,
            chat_type,
            name,
            target_name: target,
        },
    );
}

/// 官方 `ComponentUtils.formatList`：各项之间是 `", "`。
///
/// Official `ComponentUtils.formatList`: entries are separated by `", "`.
fn format_list(entries: &[Component]) -> Component {
    let mut list = Component::text("");
    for (index, entry) in entries.iter().enumerate() {
        if index > 0 {
            list = list.extra(Component::text(", "));
        }
        list = list.extra(entry.clone());
    }
    list
}

pub(crate) fn protocol_mode(mode: CommandMode) -> GameMode {
    match mode {
        CommandMode::Survival => GameMode::Survival,
        CommandMode::Creative => GameMode::Creative,
        CommandMode::Adventure => GameMode::Adventure,
        CommandMode::Spectator => GameMode::Spectator,
    }
}

fn required_message<'a>(parsed: &'a ParsedCommand, name: &str) -> Result<&'a Message, CommandFail> {
    parsed
        .get(name)
        .and_then(Value::as_message)
        .ok_or_else(|| fail("command.failed"))
}

fn required_players<'a>(
    parsed: &'a ParsedCommand,
    name: &str,
) -> Result<&'a EntitySelector, CommandFail> {
    parsed
        .get(name)
        .and_then(Value::as_entity)
        .ok_or_else(|| fail("command.failed"))
}

pub(crate) fn level_of(region: &impl crate::command::command_world::Dims, id: PlayerId) -> u8 {
    super::source::level(region, id)
}

fn player_name(region: &Region, id: PlayerId) -> String {
    if super::console::is_console(id) {
        return super::console::name(id).to_owned();
    }
    region
        .players
        .get(&id)
        .map(|player| player.name.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod teammsg_tests;
