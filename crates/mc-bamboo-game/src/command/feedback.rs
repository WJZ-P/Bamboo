//! 命令的成功和失败消息。措辞用官方的翻译键，颜色和广播对象也按官方来。
//!
//! Success and failure text. The wording uses the official translation keys, and the
//! colour and recipients follow the official rules.

use std::cell::Cell;

use mc_bamboo_command::{ErrorArg, ParseError};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::text::{Color, Component, TranslateArg};
use tracing::info;

use crate::{command::console, inbound::PlayerId, region::Region};

thread_local! {
    /// 一条命令的返回值，供 `execute store result` 读（官方 `CommandResultCallback`）。
    /// 每条命令开始时清空，最后一次 `set_result` 覆盖前一次（分叉时最后一个分支赢）。
    ///
    /// A command's return value, read by `execute store result` (official
    /// `CommandResultCallback`). Cleared at the start of each command; a later
    /// `set_result` overwrites an earlier one, so the last forked branch wins.
    static COMMAND_RESULT: Cell<Option<i32>> = const { Cell::new(None) };
}

/// 官方 `CommandResultCallback.onSuccess(result)`：命令记下自己的真实返回值。
///
/// Official `CommandResultCallback.onSuccess(result)`: a command records its real
/// return value.
pub(crate) fn set_result(value: i32) {
    COMMAND_RESULT.with(|cell| cell.set(Some(value)));
}

thread_local! {
    /// 排队端口上，链尾这条全局类命令只交给了主控、岛上拿不到它的返回值时，记下交给主控的那条
    /// `Deferred` 的编号；`/execute store` 据此把写回也交给主控，等主控跑完用真实结果写。
    ///
    /// On the queued port, when the tail global command was only handed to the master and
    /// its result is unknown on the island, the token of the `Deferred` handed over;
    /// `/execute store` then hands its write-back to the master too, which writes the real
    /// result after running the command.
    static PENDING: Cell<Option<u64>> = const { Cell::new(None) };
}

/// 给一条只交给主控的链尾命令分配编号，并记下「返回值待定」。
///
/// Allocate a token for a tail command handed only to the master and mark its result as
/// pending.
pub(crate) fn mark_pending() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let token = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    PENDING.with(|cell| cell.set(Some(token)));
    token
}

/// 取走并清空「返回值待定」的编号。
///
/// Take and clear the pending-result token.
pub(crate) fn take_pending() -> Option<u64> {
    PENDING.with(Cell::take)
}

/// 把一个计数当返回值（官方这些地方都是 `int` 计数，不会真的超过 `i32`）。
///
/// Record a count as the return value (the official code counts in `int` here, so it
/// never actually exceeds `i32`).
pub(crate) fn set_count(count: usize) {
    set_result(i32::try_from(count).unwrap_or(i32::MAX));
}

/// 取走并清空当前命令的返回值；没有命令显式设置时由调用方回退到「成功为 1」。
///
/// Take and clear the current command's result; callers fall back to "1 on success"
/// when no command set one explicitly.
pub(crate) fn take_result() -> Option<i32> {
    COMMAND_RESULT.with(Cell::take)
}

/// 执行期的失败。解析错误另带游标，用来画第二行 `command.context.here`。
///
/// An execution failure. Parse errors also carry a cursor for the second
/// `command.context.here` line.
pub(crate) struct CommandFail {
    pub message: Component,
    pub cursor: Option<usize>,
}

pub(crate) fn fail(key: &'static str) -> CommandFail {
    CommandFail {
        message: Component::translate(key, []),
        cursor: None,
    }
}

pub(crate) fn fail_with(
    key: &'static str,
    args: impl IntoIterator<Item = TranslateArg>,
) -> CommandFail {
    CommandFail {
        message: Component::translate(key, args),
        cursor: None,
    }
}

pub(crate) fn fail_parse(input: &str, error: &ParseError, cursor: usize) -> CommandFail {
    let _ = input;
    CommandFail {
        message: Component::translate(error.key, error.args.iter().map(arg_to_translate)),
        cursor: error.context_cursor(cursor),
    }
}

fn arg_to_translate(arg: &ErrorArg) -> TranslateArg {
    match arg {
        ErrorArg::Text(text) => text.clone().into(),
        ErrorArg::Int(value) => (*value).into(),
        ErrorArg::Float(value) => (*value).into(),
        ErrorArg::Bool(value) => (*value).into(),
    }
}

/// 官方 `sendFailure`：空组件套上红色，再附上原来的消息。
///
/// Official `sendFailure`: an empty component styled red, with the message appended.
fn redden(message: &Component) -> Component {
    Component::text("").color(Color::Red).extra(message.clone())
}

/// 异步重载只回复原来源；固定反馈的网络复合标签按官方的键序编码。
/// Reply to the saved reload source using the wire key order of this fixed feedback.
pub(crate) fn reload_failed(region: &mut Region, id: PlayerId) {
    if !is_silent() {
        let message = Component::translate("commands.reload.failure", []);
        let red = Component::trusted(Tag::Compound(vec![
            ("color".into(), Tag::String(Color::Red.name().into())),
            ("extra".into(), Tag::List(vec![message.tag().clone()])),
            ("text".into(), Tag::String(String::new())),
        ]));
        send_system(region, id, &red);
    }
}

/// [`OUTPUT`] 的位：静默。 / The [`OUTPUT`] bit: silent.
const SILENT: u8 = 1;
/// [`OUTPUT`] 的位：来源是 `/debug function` 的追踪器。
///
/// The [`OUTPUT`] bit: the source is the `/debug function` tracer.
const TRACED: u8 = 2;

thread_local! {
    /// 官方 `CommandSourceStack.silent`（`withSuppressedOutput`）：函数里的命令不发成功
    /// 和失败反馈。另一位是 `withSource(tracer)`：发给来源的消息记进追踪。一个格子放两位，
    /// 换来源时还是一次读写。
    ///
    /// Official `CommandSourceStack.silent` (`withSuppressedOutput`): commands inside a
    /// function send neither success nor failure feedback. The other bit is
    /// `withSource(tracer)`: messages to the source go into the trace. Both bits share one
    /// cell, so switching sources is still one access.
    static OUTPUT: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

/// 当前来源是不是静默的。
///
/// Whether the current source is silent.
pub(crate) fn is_silent() -> bool {
    OUTPUT.with(std::cell::Cell::get) & SILENT != 0
}

/// 当前来源是不是追踪器（`/debug function`）。
///
/// Whether the current source is the tracer (`/debug function`).
pub(crate) fn is_traced() -> bool {
    OUTPUT.with(std::cell::Cell::get) & TRACED != 0
}

/// 在一次回调期间把来源设成静默或者不静默，结束时恢复。追踪位不变。
///
/// Make the source silent or not for one callback and restore it afterwards. The trace
/// bit is kept.
pub(crate) fn with_silence<T>(silent: bool, f: impl FnOnce() -> T) -> T {
    let before = OUTPUT.with(std::cell::Cell::get);
    with_bits(
        if silent {
            before | SILENT
        } else {
            before & !SILENT
        },
        f,
    )
}

/// 在一次回调期间同时设好静默位和追踪位（换成一个绑定好的来源）。
///
/// Set both the silent and the trace bit for one callback (switching to a bound source).
pub(crate) fn with_output<T>(silent: bool, traced: bool, f: impl FnOnce() -> T) -> T {
    with_bits(
        if silent { SILENT } else { 0 } | if traced { TRACED } else { 0 },
        f,
    )
}

fn with_bits<T>(bits: u8, f: impl FnOnce() -> T) -> T {
    let before = OUTPUT.with(|cell| cell.replace(bits));
    let result = f();
    OUTPUT.with(|cell| cell.set(before));
    result
}

pub(crate) fn report(region: &mut Region, id: PlayerId, input: &str, failure: &CommandFail) {
    // 官方 `CommandSourceStack.handleError` 先调追踪器的 `onError`，来源静默时也调。
    // Vanilla `CommandSourceStack.handleError` calls the tracer's `onError` first, even for
    // a silent source.
    crate::datapack::exec::trace_error(&failure.message);
    if is_silent() {
        return;
    }
    send_failure(region, id, &failure.message);
    // 官方只要 `getInput() != null` 就发第二行，空命令也画 `here`。
    //
    // The official code sends the second line whenever `getInput() != null`, including an empty command.
    if let Some(cursor) = failure.cursor {
        let context = redden(&context_line(input, cursor));
        send_system(region, id, &context);
    }
}

/// 官方 `CommandSourceStack.sendFailure`：来源不静默时发红色的消息，不经过追踪器的 `onError`。
///
/// Vanilla `CommandSourceStack.sendFailure`: send the message in red unless the source is
/// silent, without the tracer's `onError`.
pub(crate) fn send_failure(region: &mut Region, id: PlayerId, message: &Component) {
    if !is_silent() {
        send_system(region, id, &redden(message));
    }
}

/// 官方 `Commands.finishParsing` 的第二行：灰色已输入部分可点击补全，剩下的红下划线。
/// 结构照官方：空的灰色父组件带点击，省略号、已输入的那一截、剩下的部分和 `here` 依次是
/// 它的子组件，空字符串不追加（`MutableComponent.append(String)`）。
///
/// The second line from official `Commands.finishParsing`: the grey consumed text suggests
/// the command, and the remainder is red and underlined. The structure is official: an
/// empty grey parent with the click whose children are the ellipsis, the consumed slice,
/// the rest and `here` in order, empty strings not appended
/// (`MutableComponent.append(String)`).
fn context_line(input: &str, cursor: usize) -> Component {
    let chars: Vec<char> = input.chars().collect();
    let cursor = cursor.min(chars.len());
    let start = cursor.saturating_sub(10);
    let shown: String = chars[start..cursor].iter().collect();
    let line = Component::text("")
        .color(Color::Gray)
        .suggest_command(&format!("/{input}"));
    let mut children = Vec::with_capacity(4);
    if cursor > 10 {
        children.push(Component::text("..."));
    }
    // 官方 `MutableComponent.append(String)` 对空串什么都不挂。
    // Official `MutableComponent.append(String)` appends nothing for an empty string.
    if !shown.is_empty() {
        children.push(Component::text(shown));
    }
    if cursor < chars.len() {
        let rest: String = chars[cursor..].iter().collect();
        children.push(Component::text(rest).color(Color::Red).underlined());
    }
    children.push(
        Component::translate("command.context.here", [])
            .color(Color::Red)
            .italic(),
    );
    line.with_children(children)
}

/// 组件的纯文本。官方 `MinecraftServer.sendSystemMessage` 打日志用
/// `message.getString()`；Bamboo 没有语言文件，翻译键按原文留下，再把 `with` 参数和
/// `extra` 子组件依次拼上（相当于 `Component.getString()` 不查语言表的版本）。
///
/// Plain text of a component. Official `MinecraftServer.sendSystemMessage` logs
/// `message.getString()`; Bamboo has no language file, so translation keys stay as-is
/// and `with` args / `extra` children are appended in order.
fn plain_text(content: &Component) -> String {
    fn walk(tag: &Tag, out: &mut String) {
        match tag {
            Tag::String(text) => out.push_str(text),
            Tag::Byte(value) => out.push_str(&value.to_string()),
            Tag::Short(value) => out.push_str(&value.to_string()),
            Tag::Int(value) => out.push_str(&value.to_string()),
            Tag::Long(value) => out.push_str(&value.to_string()),
            Tag::Float(value) => out.push_str(&value.to_string()),
            Tag::Double(value) => out.push_str(&value.to_string()),
            Tag::Compound(entries) => {
                for (key, value) in entries {
                    if key == "with"
                        && let Tag::List(args) = value
                    {
                        out.push('(');
                        for (i, arg) in args.iter().enumerate() {
                            if i > 0 {
                                out.push_str(", ");
                            }
                            walk(arg, out);
                        }
                        out.push(')');
                    } else if matches!(key.as_str(), "text" | "translate" | "extra") {
                        walk(value, out);
                    }
                }
            }
            Tag::List(items) => {
                for item in items {
                    walk(item, out);
                }
            }
            _ => {}
        }
    }
    let mut out = String::new();
    walk(content.tag(), &mut out);
    out
}

pub(crate) fn send_system(region: &mut Region, id: PlayerId, content: &Component) {
    // 官方 `Tracer.sendSystemMessage`：来源换成了追踪器时消息记进追踪。
    // Vanilla `Tracer.sendSystemMessage`: with the tracer as the source the message goes
    // into the trace.
    if is_traced() && crate::datapack::exec::trace_message(content) {
        return;
    }
    if crate::base_command_block::capture_output(id, content) {
        return;
    }
    if id == console::RCON {
        console::capture(content);
        return;
    }
    if console::is_console(id) {
        // 官方控制台来源的 `MinecraftServer.sendSystemMessage`：把反馈打进日志。
        // Official console source `MinecraftServer.sendSystemMessage`: log the feedback.
        #[cfg(feature = "oracle-samples")]
        super::tick_replay::record_server_message(content);
        info!("{}", plain_text(content));
    } else {
        // 官方 `CommandSourceStack.sendSuccess` / `sendFailure` 最后都走
        // `ServerPlayer.sendSystemMessage`，隐藏聊天时不发非 overlay 系统消息。
        //
        // Official `CommandSourceStack.sendSuccess` / `sendFailure` both end at
        // `ServerPlayer.sendSystemMessage`, which suppresses non-overlay messages for hidden chat.
        if region.players.contains_key(&id)
            || super::command_world::broken(super::command_world::DimBreak::NoFeedbackRoute)
        {
            crate::chat::send_system_message(region, id, content, false);
        } else {
            // 来源不在这一份里（`/execute in` 换到了别的维度）：主控把这条交给拿着他的那一份
            // （命令收尾时按收集到的投递发，见 `World::on_master_world`）；岛上没有在收集，
            // 什么都不做，和以前一样。
            // The source is not in this share (`/execute in` switched dimensions): the
            // master hands this to the share holding them (delivered with the collected
            // deliveries when the command ends, see `World::on_master_world`); on an island
            // nothing is being collected and nothing happens, as before.
            let content = content.clone();
            region.links.fan_out(move || {
                std::sync::Arc::new(move |region: &mut Region| {
                    crate::chat::send_system_message(region, id, &content, false);
                })
            });
        }
    }
}

/// 官方 `sendSuccess`。`broadcast` 为真时，其他 OP 收到灰色斜体的 `chat.type.admin`。
///
/// Official `sendSuccess`. When `broadcast` is set, other ops receive a grey italic
/// `chat.type.admin` line.
pub(crate) fn success(region: &mut Region, source: PlayerId, message: Component, broadcast: bool) {
    if is_silent() {
        return;
    }
    // 追踪器的 `acceptsSuccess` 恒真、`shouldInformAdmins` 恒假：只记进追踪，不通知 OP。
    // The tracer's `acceptsSuccess` is always true and `shouldInformAdmins` always false:
    // the message only goes into the trace and operators are not told.
    if is_traced() && crate::datapack::exec::trace_message(&message) {
        return;
    }
    let console = console::is_console(source);
    // 官方 `CommandSourceStack.sendSuccess` 的两道门：
    //   shouldSendSystemMessage = source.acceptsSuccess() && !silent
    //   shouldBroadcast = broadcast && source.shouldInformAdmins() && !silent
    // 官方 `ServerPlayer.acceptsSuccess()` 是 `send_command_feedback` 规则、控制台来源恒 true；
    // 官方 `DedicatedServer.shouldInformAdmins()` 是 `broadcast-console-to-ops`、玩家来源恒 true。
    // `send_command_feedback` 另外管 `broadcastToAdmins` 里发给 OP 的那一份。
    //
    // Official `CommandSourceStack.sendSuccess` gates its own message with
    // `source.acceptsSuccess()` (the `send_command_feedback` rule for players, always true
    // for the console) and the op broadcast with `broadcast && source.shouldInformAdmins()`
    // (`broadcast-console-to-ops` for the console, always true for players).
    let send_own = if console {
        true
    } else {
        region.global.send_command_feedback
    };
    if send_own {
        send_system(region, source, &message);
    }
    let command_cart = crate::base_command_block::tracks_output(source);
    let should_broadcast = broadcast
        && if source == console::RCON {
            region.global.properties.broadcast_rcon_to_ops
        } else if console {
            region.broadcast_console_to_ops
        } else if let Some(track_output) = command_cart {
            track_output
                && region
                    .global
                    .rules
                    .bool(mc_bamboo_data::gamerules::COMMAND_BLOCK_OUTPUT)
        } else {
            true
        };
    if !should_broadcast {
        return;
    }
    let name = if console {
        Component::text(console::name(source))
    } else if command_cart.is_some() {
        crate::base_command_block::display_name(region, source)
    } else {
        match region.players.get(&source) {
            Some(player) => Component::text(player.name.clone()),
            None => return,
        }
    };
    // 官方 `broadcastToAdmins`：来源不是服务器本身时，`log_admin_commands` 再追加一条日志。
    // 控制台来源的 source == server，不记这一条。
    //
    // Official `broadcastToAdmins`: the extra `log_admin_commands` line is skipped when
    // the source is the server itself (the console case); a player's command is logged.
    if source != console::SOURCE && region.global.log_admin_commands {
        info!(player = %plain_text(&name), "broadcasting command feedback");
    }
    // `broadcastToAdmins`：其他 OP 的 `chat.type.admin` 也看 `send_command_feedback`。
    // `broadcastToAdmins`: other ops' `chat.type.admin` also checks `send_command_feedback`.
    if !region.global.send_command_feedback {
        return;
    }
    let admin = Component::translate("chat.type.admin", [name.into(), message.into()])
        .color(Color::Gray)
        .italic();
    // `broadcastToAdmins` 逐个 OP 调 `ServerPlayer.sendSystemMessage`，隐藏聊天的 OP 不发。
    //
    // `broadcastToAdmins` calls `ServerPlayer.sendSystemMessage` for each op; a hidden-chat op is skipped.
    let ops: Vec<PlayerId> = region
        .players
        .iter()
        .filter(|(id, player)| **id != source && player.is_op)
        .map(|(id, _)| *id)
        .collect();
    for id in ops {
        crate::chat::send_system_message(region, id, &admin, false);
    }
    // 不在主控手里的岛上的 OP：那个岛落地时照同样的条件自己发（计划 5.5.3）。
    // Ops on islands that are away: the island sends under the same rule
    // when it lands (plan 5.5.3).
    region.links.fan_out(|| {
        std::sync::Arc::new(move |region: &mut Region| {
            let ops: Vec<PlayerId> = region
                .players
                .iter()
                .filter(|(id, player)| **id != source && player.is_op)
                .map(|(id, _)| *id)
                .collect();
            for id in ops {
                crate::chat::send_system_message(region, id, &admin, false);
            }
        })
    });
}

#[cfg(test)]
mod tests {
    use mc_bamboo_protocol::text::{Color, Component};

    use super::{context_line, plain_text};

    #[test]
    fn console_sprint_report_distinguishes_rate_from_milliseconds() {
        let report =
            Component::translate_typed("commands.tick.sprint.report", [44.into(), "22.50".into()]);
        assert_eq!(
            plain_text(&report),
            "commands.tick.sprint.report(44, 22.50)"
        );
    }

    fn here() -> Component {
        Component::translate("command.context.here", [])
            .color(Color::Red)
            .italic()
    }

    /// 官方 `Commands.finishParsing`：一个空的灰色父组件带补全点击，省略号、已输入的那一截、
    /// 剩下的红下划线部分和 `here` 依次是它的子组件；空字符串不追加
    /// （`MutableComponent.append(String)`）。
    ///
    /// Official `Commands.finishParsing`: an empty grey parent with the suggest click
    /// whose children are the ellipsis, the consumed slice, the red underlined rest and
    /// `here`, in order; empty strings are not appended (`MutableComponent.append(String)`).
    #[test]
    fn the_context_line_has_the_official_structure() {
        let parent = |input: &str| {
            Component::text("")
                .color(Color::Gray)
                .suggest_command(&format!("/{input}"))
        };
        let rest = |text: &str| Component::text(text).color(Color::Red).underlined();
        let long = "scoreboard players set #a x abc";
        assert_eq!(
            context_line(long, 28),
            parent(long).with_children([
                Component::text("..."),
                Component::text(" set #a x "),
                rest("abc"),
                here()
            ])
        );
        assert_eq!(
            context_line("foo bar", 4),
            parent("foo bar").with_children([Component::text("foo "), rest("bar"), here()])
        );
        assert_eq!(
            context_line("foo", 0),
            parent("foo").extra(rest("foo")).extra(here())
        );
        assert_eq!(
            context_line("foo", 3),
            parent("foo").with_children([Component::text("foo"), here()])
        );
    }
}
