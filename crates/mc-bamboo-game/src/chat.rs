//! 聊天和命令。
//!
//! 聊天是全服的事情：这里只拼出要广播的帧，发给谁由 `World` 决定。
//! 没签名的玩家聊天仍是 `player_chat`，发送者是这名玩家。刷屏计数在 [`TickThrottler`] 里。
//!
//! 命令的解析和执行在 `command`。这里留下聊天，以及命令和聊天共用的刷屏计数。
//!
//! Command parsing and execution live in `command`. This module keeps chat and the
//! spam counters shared by chat and commands.

use mc_bamboo_data::{
    registries::chat_type,
    world_registries::{ChatKey, ChatParameter, chat_type_id},
};
use mc_bamboo_protocol::{
    packet::play::{AwardStats, ChatVisibility, ClientCommandKind, LastSeenUpdate, SystemChat},
    text::{Color, Component, is_allowed_chat_character},
};
use tracing::info;

use crate::{
    inbound::PlayerId,
    links::Links,
    plugin::chat_format::{self, Outcome},
    region::Region,
    secure_chat,
};

const ILLEGAL_CHARACTERS: &str = "multiplayer.disconnect.illegal_characters";
const SPAM: &str = "disconnect.spam";
const CHAT_DISABLED: &str = "chat.disabled.options";

/// 每条消息或者命令给 [`TickThrottler`] 加多少。
const SPAM_INCREMENT_STEP: i32 = 20;
/// `TickThrottler(20, 20 * 秒数)`：动作一次加 20，每 tick 减 1，到阈值就算刷屏。
/// 秒数是 `server.properties` 的 `chat-spam-threshold-seconds` /
/// `command-spam-threshold-seconds`（默认都是 10），不是游戏规则。
///
/// `TickThrottler(20, 20 * seconds)`: each action adds 20, each tick subtracts 1,
/// and reaching the threshold counts as spam. The seconds come from
/// `chat-spam-threshold-seconds` / `command-spam-threshold-seconds` in
/// `server.properties` (both default to 10), not from a game rule.
#[derive(Debug, Default)]
struct TickThrottler {
    count: i32,
}

impl TickThrottler {
    fn increment(&mut self) {
        self.count += SPAM_INCREMENT_STEP;
    }

    fn tick(&mut self) {
        if self.count > 0 {
            self.count -= 1;
        }
    }

    /// 官方 `isUnderThreshold`：阈值不大于 0 时永远不算刷屏。
    ///
    /// Official `isUnderThreshold`: a threshold of 0 or less never counts as spam.
    fn is_under_threshold(&self, seconds: i32) -> bool {
        let threshold = SPAM_INCREMENT_STEP.wrapping_mul(seconds);
        threshold <= 0 || self.count < threshold
    }
}

/// 一名玩家的刷屏计数。官方的聊天和命令各有一个，互不影响。
#[derive(Debug, Default)]
pub(crate) struct SpamThrottlers {
    chat: TickThrottler,
    command: TickThrottler,
}

/// `ServerGamePacketListenerImpl.tick` 里的 `chatSpamThrottler.tick()` 和 `commandSpamThrottler.tick()`。
pub(crate) fn tick_spam_throttlers(region: &mut Region) {
    for player in region.players.values_mut() {
        player.spam.chat.tick();
        player.spam.command.tick();
    }
}

/// `detectChatRateSpam`：`World` 广播之后才调用，压线的那条消息所有人都收得到。
pub(crate) fn detect_chat_rate_spam(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        let is_op = player.is_op;
        let seconds = region.global.properties.chat_spam_threshold_seconds;
        detect_rate_spam(&mut region.links, id, &mut player.spam.chat, seconds, is_op);
    }
}

/// `detectCommandRateSpam`。命令无论成败都计数。
///
/// `detectCommandRateSpam`. Counted whether the command succeeded or failed.
pub(crate) fn detect_command_rate_spam(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        let is_op = player.is_op;
        let seconds = region.global.properties.command_spam_threshold_seconds;
        detect_rate_spam(
            &mut region.links,
            id,
            &mut player.spam.command,
            seconds,
            is_op,
        );
    }
}

/// `detectRateSpam`。官方不踢 OP，也不踢单人游戏的房主。Bamboo 没有单人房主。
///
/// `detectRateSpam`. Official servers do not kick ops, or the owner of a singleplayer world.
/// Bamboo has no singleplayer owner.
fn detect_rate_spam(
    links: &mut Links,
    id: PlayerId,
    throttler: &mut TickThrottler,
    seconds: i32,
    is_op: bool,
) {
    throttler.increment();
    if !throttler.is_under_threshold(seconds) && !is_op {
        links.kick(id, &Component::translate(SPAM, []));
    }
}

/// 命令文本里有官方不允许的字符时踢掉玩家，并返回 `true`。
///
/// Kicks the player when the command text contains a character the official server rejects,
/// and returns `true`.
pub(crate) fn reject_illegal_command(region: &mut Region, id: PlayerId, command: &str) -> bool {
    if is_legal(command) {
        return false;
    }
    kick_for_illegal_characters(region, id);
    true
}

/// `handleChat`。返回 `true` 时调用方要记一次聊天刷屏，和官方一样只有真的广播了才计数。
///
/// `handleChat`. The caller counts chat spam when this returns `true`. Official servers do that
/// only after a message was actually broadcast.
/// 聊天消息的内容。发送者的队伍显示读岛上的全局快照。
///
/// The chat message. The sender's team display comes from the island's global snapshot.
pub(crate) struct ChatMessage<'a> {
    pub text: String,
    pub signature: Option<[u8; 256]>,
    pub time_millis: i64,
    pub salt: i64,
    pub last_seen: &'a LastSeenUpdate,
}

pub(crate) fn on_chat(region: &mut Region, id: PlayerId, message: ChatMessage<'_>) -> bool {
    let ChatMessage {
        text: message,
        signature,
        time_millis,
        salt,
        last_seen,
    } = message;
    // 已读窗口在非法字符和隐藏聊天之前套用，官方 `unpackAndApplyLastSeen` 也是这样。
    //
    // The seen window is applied before the illegal-character and hidden-chat checks.
    // Official `unpackAndApplyLastSeen` does the same.
    if !secure_chat::apply_last_seen(region, id, last_seen) {
        return false;
    }
    if !is_legal(&message) {
        kick_for_illegal_characters(region, id);
        return false;
    }
    let hidden = region
        .players
        .get(&id)
        .is_some_and(|player| player.client.chat_visibility == ChatVisibility::Hidden);
    if hidden {
        let notice = Component::translate(CHAT_DISABLED, []).color(Color::Red);
        // 官方 `tryHandleChat` 里「聊天已关闭」的提示直接 `connection.send`，不看可见性，
        // 所以连 HIDDEN 玩家也发。别处发系统消息要走 [`send_system_message`]。
        //
        // The "chat disabled" notice in official `tryHandleChat` goes straight through
        // `connection.send` with no visibility check, so even a HIDDEN player receives it.
        // System messages elsewhere must go through [`send_system_message`].
        region.links.send(
            id,
            &SystemChat {
                content: &notice,
                overlay: false,
            },
        );
        return false;
    }
    let name = match region.players.get(&id) {
        Some(player) => player.name.clone(),
        None => return false,
    };
    match secure_chat::accept_chat(region, id, &message, signature, time_millis, salt) {
        Ok(signed) => {
            let mut shown = secure_chat::Shown::default();
            if region.hook_mask & (1 << mc_bamboo_plugin::abi::PLAYER_CHAT) != 0 {
                let (outcome, draft) = chat_format::event(region, id, &message);
                shown = secure_chat::Shown {
                    unsigned: draft.content,
                    only: draft.recipients.map(std::sync::Arc::new),
                };
                match outcome {
                    Outcome::Original => {}
                    Outcome::Cancelled => return false,
                    Outcome::Replace(content) => {
                        info!("{}", log_text(&content));
                        broadcast_chat_replacement(region, &content, shown.only);
                        return true;
                    }
                    Outcome::Decorate(decoration) => {
                        let display = decoration
                            .sender
                            .unwrap_or_else(|| region.global.scoreboard.format_player_name(&name));
                        let trusted = signed.is_trusted(region.now_millis());
                        let target = decoration.target.as_ref();
                        match decoration.binding {
                            chat_format::Binding::Registry(id) => {
                                log_decorated_broadcast(trusted, id, &display, target, &message);
                                secure_chat::broadcast(
                                    region, &signed, id, &display, target, shown,
                                );
                            }
                            chat_format::Binding::Inline(binding) => {
                                let sender = component_text(&display);
                                let target_text = target.map(component_text).unwrap_or_default();
                                log_trust(
                                    trusted,
                                    &decorated_line(
                                        &binding.chat.translation_key,
                                        &binding.chat.parameters,
                                        &sender,
                                        &target_text,
                                        &message,
                                    ),
                                );
                                secure_chat::broadcast(
                                    region, &signed, binding, &display, target, shown,
                                );
                            }
                        }
                        return true;
                    }
                }
            }
            let trusted = signed.is_trusted(region.now_millis());
            let display = region.global.scoreboard.format_player_name(&name);
            log_player_broadcast(
                trusted,
                chat_type_id(ChatKey::Chat),
                &component_text(&display),
                &message,
            );
            secure_chat::broadcast(
                region,
                &signed,
                chat_type_id(ChatKey::Chat),
                &display,
                None,
                shown,
            );
            true
        }
        Err(()) => false,
    }
}

/// 官方 `PlayerList.logChatMessage`：日志里是 `ChatType.Bound.decorate` 的纯文本。
/// 不可信的消息前面加 `[Not Secure]`。
///
/// Official `PlayerList.logChatMessage`: the log shows the plain text of
/// `ChatType.Bound.decorate`. Untrusted messages are prefixed with `[Not Secure]`.
pub(crate) fn log_player_broadcast(trusted: bool, chat_type_id: i32, name: &str, content: &str) {
    let registries = mc_bamboo_data::world_registries::active();
    let world = registries
        .as_deref()
        .and_then(|world| world.chat_types.as_ref())
        .and_then(|table| table.decorations.get(usize::try_from(chat_type_id).ok()?));
    let line = match world {
        Some(decoration) => decorated_line(
            &decoration.translation_key,
            &decoration.parameters,
            name,
            "",
            content,
        ),
        None => match chat_type_id {
            chat_type::SAY_COMMAND => format!("[{name}] {content}"),
            chat_type::EMOTE_COMMAND => format!("* {name} {content}"),
            _ => format!("<{name}> {content}"),
        },
    };
    log_trust(trusted, &line);
}

fn log_decorated_broadcast(
    trusted: bool,
    chat_type_id: i32,
    sender: &Component,
    target: Option<&Component>,
    body: &str,
) {
    use mc_bamboo_data::world_registries::CORE_CHAT_DECORATIONS;

    let registries = mc_bamboo_data::world_registries::active();
    let world = registries
        .as_deref()
        .and_then(|world| world.chat_types.as_ref());
    let decoration = usize::try_from(chat_type_id)
        .ok()
        .and_then(|id| match world {
            Some(table) => table
                .decorations
                .get(id)
                .map(|entry| (entry.translation_key.as_str(), entry.parameters.as_slice())),
            None => CORE_CHAT_DECORATIONS
                .get(id)
                .map(|entry| (entry.translation_key, entry.parameters)),
        });
    let Some((key, parameters)) = decoration else {
        return;
    };
    let sender = component_text(sender);
    let target = target.map(component_text).unwrap_or_default();
    log_trust(
        trusted,
        &decorated_line(key, parameters, &sender, &target, body),
    );
}

fn decorated_line(
    key: &str,
    parameters: &[ChatParameter],
    sender: &str,
    target: &str,
    content: &str,
) -> String {
    use mc_bamboo_nbt::Tag;

    let arguments = parameters
        .iter()
        .map(|parameter| {
            Tag::String(
                match parameter {
                    ChatParameter::Sender => sender,
                    ChatParameter::Target => target,
                    ChatParameter::Content => content,
                }
                .to_owned(),
            )
        })
        .collect();
    component_text(&Component::trusted(Tag::Compound(vec![
        ("translate".to_owned(), Tag::String(key.to_owned())),
        ("with".to_owned(), Tag::List(arguments)),
    ])))
}

fn component_text(component: &Component) -> String {
    let mut text = String::new();
    crate::command::rcon_text::append(component.tag(), &mut text);
    text
}

/// 日志里一条消息只占一行：队伍前缀、物品名这些里的换行和别的控制字符写成转义。
///
/// One message is one log line: line breaks and other control characters from team prefixes,
/// item names and the like are written as escapes.
pub(crate) fn one_line(text: String) -> String {
    let breaks = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
    if !text.contains(breaks) {
        return text;
    }
    let mut line = String::with_capacity(text.len() + 8);
    for c in text.chars() {
        if breaks(c) {
            line.extend(c.escape_default());
        } else {
            line.push(c);
        }
    }
    line
}

/// 组件在日志里的样子：英文，一行。 / A component as logged: English, on one line.
pub(crate) fn log_text(content: &Component) -> String {
    one_line(component_text(content))
}

fn log_trust(trusted: bool, line: &str) {
    let line = one_line(line.to_owned());
    if trusted {
        info!("{line}");
    } else {
        info!("[Not Secure] {line}");
    }
}

fn broadcast_chat_replacement(
    region: &mut Region,
    content: &Component,
    only: Option<secure_chat::Recipients>,
) {
    let frames = crate::links::encode_frames(&SystemChat {
        content,
        overlay: false,
    });
    send_chat_replacement(region, &frames, only);
}

fn send_chat_replacement(
    region: &mut Region,
    frames: &[u8],
    only: Option<secure_chat::Recipients>,
) {
    for (id, player) in &region.players {
        let picked = only.as_ref().is_none_or(|only| only.contains(id));
        if picked && player.client.chat_visibility == ChatVisibility::Full {
            region.links.send_frames(*id, frames);
        }
    }
    region.links.fan_out(|| {
        let frames: std::sync::Arc<[u8]> = frames.into();
        std::sync::Arc::new(move |region| send_chat_replacement(region, &frames, only.clone()))
    });
}

/// `client_command`：`RequestStats` 回 `award_stats`；`PerformRespawn` 走官方
/// `ServerGamePacketListenerImpl.handleClientCommand` 的死亡重生入口
/// （血量大于 0 时直接忽略，所以已经重生后再发一次不会重生第二次）。
/// 其他动作忽略。`chat-join.md` 第 4 节。
///
/// `client_command`: `RequestStats` answers with `award_stats`; a
/// `PerformRespawn` while dead runs the official respawn path (health > 0
/// ignores it, so a repeat after respawning cannot respawn twice). Others are
/// ignored.
pub(crate) fn on_client_command(region: &mut Region, id: PlayerId, action: ClientCommandKind) {
    if action == ClientCommandKind::RequestStats {
        // 官方 `ServerStatsCounter.sendStats`：`getDirty()` 取走全部脏项，发累计值。
        //
        // Official `ServerStatsCounter.sendStats`: `getDirty()` takes every dirty entry and
        // the cumulative values are sent.
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        let stats = player.item_use_stats.counter.take_dirty();
        region.links.send(id, &AwardStats { stats: &stats });
    } else if action == ClientCommandKind::PerformRespawn {
        crate::player_respawn::respawn(region, id);
    }
}

fn is_legal(text: &str) -> bool {
    text.chars().all(is_allowed_chat_character)
}

fn kick_for_illegal_characters(region: &mut Region, id: PlayerId) {
    region
        .links
        .kick(id, &Component::translate(ILLEGAL_CHARACTERS, []));
}

/// 官方 `ServerPlayer.acceptsSystemMessages(boolean overlay)`：聊天可见性是 `HIDDEN`
/// 时只接受 overlay，其他可见性一律接受。
///
/// Official `ServerPlayer.acceptsSystemMessages(boolean overlay)`: a HIDDEN chat accepts
/// only overlay messages; every other visibility accepts everything.
pub(crate) fn accepts_system_messages(visibility: ChatVisibility, overlay: bool) -> bool {
    visibility != ChatVisibility::Hidden || overlay
}

/// 官方 `ServerPlayer.sendSystemMessage(Component, boolean overlay)`：先看可见性再发包。
/// 命令的成功/失败、广播给 OP 的 `chat.type.admin`、签名命令失败等系统消息都走这里。
///
/// Official `ServerPlayer.sendSystemMessage(Component, boolean overlay)`: check visibility
/// before sending. Command feedback, the `chat.type.admin` broadcast to ops, and secure-chat
/// failures all come through here.
#[cfg(feature = "oracle-samples")]
pub(crate) mod oracle_feedback {
    std::thread_local! {
    /// 对拍用：按发生顺序记下发给玩家的系统消息组件。
    static ORACLE_FEEDBACK: std::cell::RefCell<Vec<mc_bamboo_protocol::text::Component>> =
        const { std::cell::RefCell::new(Vec::new()) };
    }

    pub fn len() -> usize {
        ORACLE_FEEDBACK.with(|list| list.borrow().len())
    }

    pub fn from(start: usize) -> Vec<mc_bamboo_protocol::text::Component> {
        ORACLE_FEEDBACK.with(|list| list.borrow()[start..].to_vec())
    }

    /// 广播复用已编码的包，在实际发出的每个收件人处记录一次。
    /// Broadcasts reuse encoded frames. Record a message for each actual recipient.
    pub fn record_broadcast(mut frames: &[u8]) {
        use mc_bamboo_protocol::{components::cursor::Cursor, frame, text::Component};
        while let Ok(Some(header)) = frame::find_frame(frames, frame::MAX_FRAME_LEN) {
            let end = header.header_len + header.payload_len;
            let mut r = Cursor::new(&frames[header.header_len..end]);
            if r.varint().ok() == Some(mc_bamboo_data::packets::play::clientbound::SYSTEM_CHAT)
                && let Ok(tag) = r.nbt_tag()
            {
                push(&Component::trusted(tag));
            }
            frames = &frames[end..];
        }
    }

    pub fn push(content: &mc_bamboo_protocol::text::Component) {
        ORACLE_FEEDBACK.with(|list| list.borrow_mut().push(content.clone()));
    }
}

pub(crate) fn send_system_message(
    region: &mut Region,
    id: PlayerId,
    content: &Component,
    overlay: bool,
) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let visibility = player.client.chat_visibility;
    if accepts_system_messages(visibility, overlay) {
        #[cfg(feature = "oracle-samples")]
        oracle_feedback::push(content);
        region.links.send_with(id, |out| {
            append_system(
                out,
                content,
                overlay,
                accepts_system_messages(visibility, false),
            );
            Ok(())
        });
    }
}

fn append_system(out: &mut Vec<u8>, content: &Component, overlay: bool, visible: bool) {
    // 编码器失败时已撤回这一帧。回退包没有自己的失败回调。
    // The encoder rolls back this frame. The fallback has no failure listener of its own.
    if mc_bamboo_protocol::frame::append_frame(out, &SystemChat { content, overlay }).is_err()
        && visible
    {
        append_undelivered(out, content);
    }
}

fn append_undelivered(out: &mut Vec<u8>, content: &Component) {
    let mut text = String::new();
    crate::command::rcon_text::append_until::<{ 256 * 3 }>(content.tag(), &mut text);
    let prefix: Vec<_> = text.encode_utf16().take(256).collect();
    let quoted = Component::text(String::from_utf16_lossy(&prefix)).color(Color::Yellow);
    let notice = Component::translate("multiplayer.message_not_delivered", [quoted.into()])
        .color(Color::Red);
    crate::links::append_frames(
        out,
        &SystemChat {
            content: &notice,
            overlay: false,
        },
    );
}

/// 广播接收者另按非快捷栏消息检查可见性。
/// Broadcast recipients are filtered separately for non-overlay visibility.
pub(crate) fn system_frames(content: &Component) -> Vec<u8> {
    let mut out = Vec::new();
    append_system(&mut out, content, false, true);
    out
}

/// 连接层写失败时，从未压缩的系统消息包恢复一次回退通知。调用者检查当前可见性。
/// Recover a single notice from a failed uncompressed system packet. The caller checks visibility.
pub fn system_message_failure(payload: &[u8]) -> Option<Vec<u8>> {
    let (id, len) = mc_bamboo_protocol::codec::decode_varint(payload).ok()?;
    if id != mc_bamboo_data::packets::play::clientbound::SYSTEM_CHAT {
        return None;
    }
    let mut reader =
        mc_bamboo_nbt::Reader::new(&payload[len..], mc_bamboo_nbt::Accounter::new(64 << 20));
    let tag = reader.any_tag().ok()??;
    let mut out = Vec::new();
    append_undelivered(&mut out, &Component::trusted(tag));
    Some(out)
}

/// 官方 `PlayerList.broadcastSystemMessage`：先记一行日志（`MinecraftServer.sendSystemMessage`），
/// 再发给全服收系统消息的玩家，`except` 除外。
///
/// Official `PlayerList.broadcastSystemMessage`: log one line
/// (`MinecraftServer.sendSystemMessage`), then send to every player on the server who takes
/// system messages, except `except`.
pub(crate) fn tell_everyone(region: &mut Region, content: &Component, except: Option<PlayerId>) {
    tell_everyone_in(&region.players, &mut region.links, content, except);
}

/// [`tell_everyone`] 只用玩家表和连接的那一半：实体循环里区域已经拆开时用。
/// [`tell_everyone`] with just the players and links, for when the region is split up.
pub(crate) fn tell_everyone_in(
    players: &crate::player::PlayerMap,
    links: &mut Links,
    content: &Component,
    except: Option<PlayerId>,
) {
    // 预演的命令稍后还要真的执行一遍，日志到那时再写。
    // A command being previewed runs for real later and is logged then.
    if !links.muted() {
        log_told(content);
    }
    broadcast_system_frames(players, links, &system_frames(content), except);
}

/// 官方 `MinecraftServer.sendSystemMessage`。说给全服听的一条只记一次，与有几个岛无关。
///
/// Official `MinecraftServer.sendSystemMessage`. Something said to the whole server is logged
/// once, however many islands there are.
pub(crate) fn log_told(content: &Component) {
    info!("System chat: {}", log_text(content));
}

/// 官方 `PlayerList.broadcastSystemMessage` 的逐玩家可见性过滤：把编好的非 overlay
/// `SystemChat` 帧发给所有没把聊天设成「隐藏」的玩家，`except` 是要跳过的人
/// （进服消息跳过刚进来的玩家）。链路已关的玩家由 `Links::send_frames` 自己丢掉。不写日志，
/// 见 [`tell_everyone`]。
///
/// Per-recipient visibility filter of official `PlayerList.broadcastSystemMessage`: sends
/// encoded non-overlay `SystemChat` frames to every player who has not hidden chat; `except`
/// is skipped (join messages skip the joining player). Players with a closed link are dropped
/// by `Links::send_frames` itself. Logs nothing; see [`tell_everyone`].
pub(crate) fn broadcast_system_message(
    region: &mut Region,
    frames: &[u8],
    except: Option<PlayerId>,
) {
    broadcast_system_frames(&region.players, &mut region.links, frames, except);
}

/// [`broadcast_system_message`] 只用玩家表和连接的那一半：实体循环里区域已经拆开时用。
pub(crate) fn broadcast_system_frames(
    players: &crate::player::PlayerMap,
    links: &mut Links,
    frames: &[u8],
    except: Option<PlayerId>,
) {
    let skipped = except.into_iter().collect();
    send_system_frames(players, links, frames, &skipped);
    // 别的岛上的接收者：照同样的条件在他们自己的岛上发（计划 5.5.3）。
    // Receivers on other islands are sent to there under the same rule (plan 5.5.3).
    let mut here = skipped;
    here.extend(players.keys());
    let frames: std::sync::Arc<[u8]> = frames.into();
    links.tell_others(here, move |region, heard| {
        send_system_frames(&region.players, &mut region.links, &frames, heard);
    });
}

/// 只发给这一份玩家表里收系统消息的人，跳过 `except`：调用方自己逐个岛走一遍时用。
///
/// Send only to the players of this table who take system messages, leaving out `except`: for
/// callers that go through the islands themselves.
pub(crate) fn send_system_frames(
    players: &crate::player::PlayerMap,
    links: &mut Links,
    frames: &[u8],
    except: &std::collections::BTreeSet<PlayerId>,
) {
    for (&id, player) in players {
        if !except.contains(&id) && accepts_system_messages(player.client.chat_visibility, false) {
            #[cfg(feature = "oracle-samples")]
            oracle_feedback::record_broadcast(frames);
            links.send_frames(id, frames);
        }
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::{service_key, sign_profile};
