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

/// 主控执行编号。岛上能试算时，计分板和命令存储可以先写快照。
/// Master execution token. A preview can write scores and storage on the snapshot.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pending {
    /// 0 是 [`mark_unknown`]，主控不会有这个编号的结果。
    /// 0 is [`mark_unknown`]; the master never has a result under it.
    pub(crate) token: u64,
    pub(crate) preview: bool,
}

thread_local! {
    static PENDING: Cell<Option<Pending>> = const { Cell::new(None) };
}

/// 返回值以主控为准，`store` 按执行编号接收。
/// A `store` receives the master's final result by token.
pub(crate) fn mark_pending(preview: bool) -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let token = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    PENDING.with(|cell| cell.set(Some(Pending { token, preview })));
    token
}

/// 这条命令由别的岛排给主控，这个岛不知道它的结果：`store` 什么都不写。
/// Another island queues this command for the master and this one never learns its result: a
/// `store` writes nothing.
pub(crate) fn mark_unknown() {
    PENDING.with(|cell| {
        cell.set(Some(Pending {
            token: 0,
            preview: false,
        }))
    });
}

pub(crate) fn take_pending() -> Option<Pending> {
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
        message: Component::translate(
            error.key,
            error
                .args
                .iter()
                .map(|arg| arg_to_translate(error.key, arg)),
        ),
        cursor: error.context_cursor(cursor),
    }
}

fn arg_to_translate(key: &str, arg: &ErrorArg) -> TranslateArg {
    match arg {
        ErrorArg::Text(text) => text.clone().into(),
        ErrorArg::Int(value) => (*value).into(),
        ErrorArg::Float(value) if key.starts_with("argument.float.") => (*value as f32).into(),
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

/// 保存栅栏完成后才发送最终反馈。 / Report completion only after the save barrier.
pub(crate) fn save_completed(region: &mut Region, source: PlayerId, ok: bool) {
    if ok {
        success(
            region,
            source,
            Component::translate("commands.save.success", []),
            true,
        );
    } else {
        report(region, source, "save-all", &fail("commands.save.failed"));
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

/// 反馈没有人看：静默，也没有追踪器在记失败的原因。
///
/// Nobody reads feedback: silent, and no tracer records why commands fail.
pub(crate) fn is_unread() -> bool {
    OUTPUT.with(std::cell::Cell::get) == SILENT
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
        if id == console::SOURCE {
            console::note_failure();
        }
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

/// 官方 `CommandSyntaxException.getMessage()`：消息的英文纯文本，有游标时接上
/// ` at position <游标>: <前十个字符>…<--[HERE]`（超过十个字符时前面加 `...`）。
///
/// Vanilla `CommandSyntaxException.getMessage()`: the message as English plain text, followed
/// when there is a cursor by ` at position <cursor>: <ten characters before it><--[HERE]`
/// (with a leading `...` past ten characters).
pub(crate) fn syntax_message(input: &str, fail: &CommandFail) -> String {
    let mut out = plain_text(&fail.message);
    if let Some(cursor) = fail.cursor {
        let chars: Vec<char> = input.chars().collect();
        let end = cursor.min(chars.len());
        out.push_str(" at position ");
        out.push_str(&cursor.to_string());
        out.push_str(": ");
        if end > 10 {
            out.push_str("...");
        }
        out.extend(&chars[end.saturating_sub(10)..end]);
        out.push_str("<--[HERE]");
    }
    out
}

/// 组件的纯文本：官方 `MinecraftServer.sendSystemMessage` 打日志用的 `message.getString()`，
/// 翻译键按专用服务端自带的英语语言表展开。
///
/// Plain text of a component: the `message.getString()` that vanilla
/// `MinecraftServer.sendSystemMessage` logs, with translation keys resolved through the
/// dedicated server's bundled English language table.
fn plain_text(content: &Component) -> String {
    let mut out = String::new();
    super::rcon_text::append(content.tag(), &mut out);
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
        let text = plain_text(content);
        if id == console::SOURCE {
            console::note(&text);
        }
        // 插件的回话可以有几行，各记一条：名字里的换行也就冒充不了别的日志。
        // A plugin's reply may span lines. Each is a record of its own, so a line break in a name
        // cannot pass for another log line.
        for line in text.split('\n') {
            info!("System chat: {}", crate::chat::one_line(line.to_owned()));
        }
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
///
/// 管理员那条写的是来源的显示名，`execute as` 换过就是换上的那个实体，它可能在别的岛或者维度上。
///
/// The operators' line shows the source's display name: the entity `execute as` put in charge,
/// possibly on another island or in another dimension.
pub(crate) fn success(
    world: &mut impl super::command_world::Dims,
    source: PlayerId,
    message: Component,
    broadcast: bool,
) {
    if is_silent() {
        return;
    }
    let told = broadcast && informs_admins(world.here(), source);
    let teller = told.then(|| teller(world, source)).flatten();
    tell_success(world.here_mut(), source, message, teller);
}

/// 官方 `CommandSource.shouldInformAdmins()`。岛的快照只预演命令方块，管理员广播和日志等主控执行
/// 时再发。
///
/// Official `CommandSource.shouldInformAdmins()`. A shadow run only previews a command block; the
/// master broadcasts and logs it.
fn informs_admins(region: &Region, source: PlayerId) -> bool {
    if source == console::RCON {
        region.global.properties.broadcast_rcon_to_ops
    } else if console::is_console(source) {
        region.broadcast_console_to_ops
    } else if let Some(track_output) = crate::base_command_block::tracks_output(source) {
        track_output
            && !region.links.muted()
            && region
                .global
                .rules
                .bool(mc_bamboo_data::gamerules::COMMAND_BLOCK_OUTPUT)
    } else {
        true
    }
}

/// 官方 `CommandSourceStack.getDisplayName()`；实体已经不在了就写发起人。
/// Official `CommandSourceStack.getDisplayName()`; the sender once the entity is gone.
fn teller(world: &impl super::command_world::Dims, id: PlayerId) -> Option<Component> {
    use super::source::{self, Entity};
    match source::of(world, id).entity {
        Some(entity) => source::display_name(world, entity)
            .or_else(|| source::display_name(world, Entity::Player(id))),
        None => Some(source::speaker(world, id)),
    }
}

/// `teller` 是告诉管理员时写的名字，不用告诉时是 `None`。
/// `teller` is the name operators are shown, `None` when they are not told.
fn tell_success(
    region: &mut Region,
    source: PlayerId,
    message: Component,
    teller: Option<Component>,
) {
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
    let Some(name) = teller else {
        return;
    };
    // 官方 `broadcastToAdmins`：来源不是服务器本身时，`log_admin_commands` 再追加一条日志。
    // 控制台来源的 source == server，不记这一条。
    //
    // Official `broadcastToAdmins`: the extra `log_admin_commands` line is skipped when
    // the source is the server itself (the console case); a player's command is logged.
    let admin = Component::translate("chat.type.admin", [name.into(), message.into()])
        .color(Color::Gray)
        .italic();
    if source != console::SOURCE && region.global.log_admin_commands {
        info!("System chat: {}", crate::chat::log_text(&admin));
    }
    // `broadcastToAdmins`：其他 OP 的 `chat.type.admin` 也看 `send_command_feedback`。
    // `broadcastToAdmins`: other ops' `chat.type.admin` also checks `send_command_feedback`.
    if !region.global.send_command_feedback {
        return;
    }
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
    fn range_feedback_keeps_the_original_float_precision() {
        use mc_bamboo_nbt::Tag;
        let value = super::ErrorArg::from(-0.1_f32);
        assert_eq!(
            super::arg_to_translate("argument.float.low", &value).into_tag(),
            Tag::Float(-0.1)
        );
        let value = super::ErrorArg::from(-0.1_f64);
        assert_eq!(
            super::arg_to_translate("argument.double.low", &value).into_tag(),
            Tag::Double(-0.1)
        );
    }

    #[test]
    fn console_sprint_report_distinguishes_rate_from_milliseconds() {
        let report =
            Component::translate_typed("commands.tick.sprint.report", [44.into(), "22.50".into()]);
        assert_eq!(
            plain_text(&report),
            "Sprint completed with 44 ticks per second, or 22.50 ms per tick"
        );
    }

    /// `log_admin_commands` 那一行是 `chat.type.admin` 的纯文本（`[名字: 反馈]`）。
    ///
    /// The `log_admin_commands` line is the plain text of `chat.type.admin` (`[name: feedback]`).
    #[test]
    fn admin_log_line_reads_like_vanilla() {
        let feedback = Component::translate("commands.time.set", [1000.into()]);
        let admin = Component::translate(
            "chat.type.admin",
            [Component::text("Kitten").into(), feedback.into()],
        )
        .color(Color::Gray)
        .italic();
        assert_eq!(plain_text(&admin), "[Kitten: Set the time to 1000]");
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
