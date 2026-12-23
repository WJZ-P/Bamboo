//! 1.4 的命令、权限、名牌、告示牌和出错原因。隐身、列表次序、聊天和公告的改写在 `extended.rs`。
//! 1.4 commands, permissions, name tags, signs and why a call failed. Hiding, list order and the
//! editing of chat and announcements are in `extended.rs`.
use super::ok;
use crate::{Status, bindings};

/// 给玩家名牌加的一层，每个插件一层；没写的不管。
/// Your layer on a player's name tag, one per plugin; what you leave out stays.
#[derive(Clone, Copy, Debug, Default)]
pub struct NameTag<'a> {
    /// JSON 前缀。 / JSON prefix.
    pub prefix: Option<&'a str>,
    /// JSON 后缀。 / JSON suffix.
    pub suffix: Option<&'a str>,
    /// 颜色 0–15。 / Color 0-15.
    pub color: Option<u8>,
    /// 谁看得见名牌，`NAME_TAG_*`。 / Who sees the tag, `NAME_TAG_*`.
    pub visibility: Option<u8>,
    /// 会不会互相推，`NAME_TAG_*`。 / Whether players push each other, `NAME_TAG_*`.
    pub collision: Option<u8>,
    /// 看不看得见隐身的队友。 / Whether invisible teammates are visible.
    pub see_invisible: Option<bool>,
}

/// 设自己这一层名牌，`None` 撤掉。不动计分板，下一刻生效，插件停用时收回。
/// Set your name tag layer, `None` to remove it. The scoreboard is untouched; effective next tick
/// and withdrawn when the plugin is disabled.
///
/// ```no_run
/// # use bamboo_wasm::{NameTag, Status, api};
/// # fn tag(player: u64) -> Result<(), Status> {
/// let prefix = Some(r#"{"text":"[会长] ","color":"gold"}"#);
/// api::set_name_tag(player, Some(NameTag { prefix, ..Default::default() }))
/// # }
/// ```
pub fn set_name_tag(player: u64, tag: Option<NameTag<'_>>) -> Result<(), Status> {
    let tag = tag.map(|tag| bindings::NameTag {
        prefix: tag.prefix.map(str::to_owned),
        suffix: tag.suffix.map(str::to_owned),
        color: tag.color,
        visibility: tag.visibility,
        collision: tag.collision,
        see_invisible: tag.see_invisible,
    });
    ok(bindings::set_name_tag(player, tag.as_ref()))
}
/// `SignEdit` 里：换成这四行组件。 / In `SignEdit`: use these four component lines instead.
pub fn set_event_sign_lines(lines: [&str; 4]) -> Result<(), Status> {
    ok(bindings::set_event_sign_lines(&lines.map(str::to_owned)))
}

/// 回一句纯文字给执行命令的人：玩家进聊天，控制台进日志，RCON 进回包，命令方块进它的输出。只在命令
/// 回调里能用。比 `message(sender, ..)` 好：`sender` 为 0 时后者是对全服广播。
///
/// Answer whoever ran the command with plain text: chat, console log, RCON reply or the command
/// block's output. In command callbacks only. Prefer it to `message(sender, ..)`, which broadcasts
/// to everyone when `sender` is 0.
pub fn reply(text: &str) -> Result<(), Status> {
    reply_json(&serde_json::Value::from(text).to_string())
}
/// 同 [`reply`]，回一个 JSON 组件。 / As [`reply`], with a JSON component.
pub fn reply_json(json: &str) -> Result<(), Status> {
    ok(bindings::reply(json))
}
/// 排一条命令，不带斜杠；`None` 是控制台身份。下一刻执行，给了 `user` 时做完来一次
/// `on_task(结果值, user)`，没做成是 0。
///
/// Queue a command without its slash, as the console when `None`. It runs on the next tick; with
/// `user`, `on_task(result, user)` follows, with 0 when it failed.
pub fn run_command(
    as_player: Option<u64>,
    level: u8,
    line: &str,
    user: Option<u64>,
) -> Result<(), Status> {
    ok(bindings::run_command(
        as_player.unwrap_or(0),
        level,
        line,
        user,
    ))
}
/// 第 `index` 个权限节点和它的缺省等级，原版命令和选择器也在里面，越界是 `NOT_FOUND`。
/// Permission node `index` with its default level, vanilla commands and selectors included;
/// `NOT_FOUND` past the end.
pub fn permission_node_at(index: u32) -> Result<(String, u8), Status> {
    ok(bindings::permission_node_at(index)).map(|entry| (entry.name, entry.level))
}
/// 权限变了以后重问提供者、重发命令补全，`None` 是所有人。一刻合并成一次。
/// Ask the provider again and resend command suggestions after a permission change, `None` for
/// everyone; merged per tick.
pub fn refresh_commands(player: Option<u64>) -> Result<(), Status> {
    ok(bindings::refresh_commands(player.unwrap_or(0)))
}
/// 这次回调里最近一次失败的调用叫什么、为什么，写日志用的一句英文。没有失败过是 `NOT_FOUND`。
/// Which call last failed in this callback and why, as a sentence for the log; `NOT_FOUND` if none
/// did.
///
/// ```no_run
/// # use bamboo_wasm::{Status, api, log};
/// # fn show(player: u64, json: &str) -> Result<(), Status> {
/// if let Err(status) = api::message_json(player, json) {
///     let why = api::last_error().unwrap_or_default();
///     api::log(log::WARN, &format!("{status:?}: {why}"));
/// }
/// # Ok(())
/// # }
/// ```
pub fn last_error() -> Result<String, Status> {
    ok(bindings::last_error())
}
