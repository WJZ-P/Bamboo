//! 1.4 的命令、权限、公告、登录、聊天、隐身、名牌，和从自己的线程回到世界。
//! 1.4 commands, permissions, announcements, login, chat, hiding, name tags, and getting back into
//! the world from your own threads.
use crate::{
    Api, Event, EventData, Registrar, Status,
    abi::{self, Handle},
    context::{list, name, read, result, sized},
};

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

/// 隐身、名牌和列表次序。任何回调都能调，下一刻生效，插件停用时收回。
/// Hiding, name tags and list order. Callable in any callback, effective next tick and withdrawn
/// when the plugin is disabled.
impl Api {
    /// 隐身，`what` 是 `HIDE_*`，0 是现身。按 UUID 记，重进还在。
    /// Hide a player by `HIDE_*` bits, zero to show again. Remembered by UUID across logins.
    pub fn set_hidden(self, player: Handle, what: u32) -> Result<(), Status> {
        let f = self.0.set_hidden.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, what) })
    }
    /// 让他看得见隐身的人，给管理员用。 / Let someone see hidden players, for staff.
    pub fn set_sees_hidden(self, viewer: Handle, sees: bool) -> Result<(), Status> {
        let f = self.0.set_sees_hidden.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(viewer, sees.into()) })
    }
    /// 设自己这一层名牌，`None` 撤掉。不动计分板。 / Set your name tag layer, `None` to remove it. The
    /// scoreboard is untouched.
    ///
    /// ```no_run
    /// # use bamboo_plugin::{Api, NameTag, Status};
    /// # fn tag(api: Api, player: u64) -> Result<(), Status> {
    /// let prefix = Some(r#"{"text":"[会长] ","color":"gold"}"#);
    /// api.set_name_tag(player, Some(NameTag { prefix, ..Default::default() }))
    /// # }
    /// ```
    pub fn set_name_tag(self, player: Handle, tag: Option<NameTag<'_>>) -> Result<(), Status> {
        let f = self.0.set_name_tag.ok_or(Status::TOO_OLD)?;
        let tag = tag.map(|tag| abi::NameTag {
            size: size_of::<abi::NameTag>() as u32,
            prefix: abi::Str::borrowed(tag.prefix.unwrap_or("")),
            suffix: abi::Str::borrowed(tag.suffix.unwrap_or("")),
            color: tag.color.map_or(-1, i32::from),
            visibility: tag.visibility.unwrap_or(abi::NAME_TAG_KEEP),
            collision: tag.collision.unwrap_or(abi::NAME_TAG_KEEP),
            see_invisible: tag.see_invisible.map_or(abi::NAME_TAG_KEEP, u8::from),
            ..Default::default()
        });
        result(unsafe { f(player, crate::context::optional(&tag)) })
    }
    /// 玩家列表里的次序，大的在前，缺省是 0。 / Order in the tab list, higher first, zero by default.
    pub fn set_tab_order(self, player: Handle, order: i32) -> Result<(), Status> {
        let f = self.0.set_tab_order.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, order) })
    }
}

/// 聊天、公告和告示牌事件里用的。修改在监听器正常返回后生效。
/// For chat, announcement and sign events. Edits commit when the listener returns.
impl Api {
    /// `PlayerChat` 里：这句话只发给这些人，说话的人总收得到，签名照走。
    /// In `PlayerChat`: send only to these players. The speaker always receives it and the signature
    /// stays valid.
    pub fn chat_recipients(self, players: &[Handle]) -> Result<(), Status> {
        let f = self.0.chat_recipients.ok_or(Status::TOO_OLD)?;
        let (ptr, count) = list(players)?;
        result(unsafe { f(ptr, count) })
    }
    /// `PlayerChat` 里：只换显示出来的正文，签名照走。
    /// In `PlayerChat`: replace the shown body and keep the signature.
    pub fn chat_content(self, json: &str) -> Result<(), Status> {
        let f = self.0.chat_content.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(json)) })
    }
    /// `Announcement` 里：换成别的话。 / In `Announcement`: replace the text.
    pub fn set_event_text(self, json: &str) -> Result<(), Status> {
        let f = self.0.set_event_text.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(json)) })
    }
    /// `SignEdit` 里：换成这四行组件。 / In `SignEdit`: use these four component lines instead.
    pub fn set_event_sign_lines(self, lines: [&str; 4]) -> Result<(), Status> {
        let f = self.0.set_event_sign_lines.ok_or(Status::TOO_OLD)?;
        let lines = lines.map(abi::Str::borrowed);
        result(unsafe { f(lines.as_ptr(), 4) })
    }
}

impl Event<'_> {
    /// `PreLogin` 和 `LoginVerdict` 里：用组件写原因，拒绝登录。
    /// In `PreLogin` and `LoginVerdict`: refuse the login with a component reason.
    pub fn deny_login_json(&mut self, api: Api, reason: &str) -> Result<(), Status> {
        if !matches!(
            self.data,
            EventData::PreLogin { .. } | EventData::LoginVerdict { .. }
        ) {
            return Err(Status::INVALID);
        }
        let f = api.0.deny_login_json.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(reason)) })?;
        result(self.set_cancelled(true))
    }
}

/// 命令。[`Self::reply`] 和 [`Self::sender_info`] 只在命令回调里能用。
/// Commands. [`Self::reply`] and [`Self::sender_info`] work in command callbacks only.
impl Api {
    /// 回一句纯文字给执行的人：玩家进聊天，控制台进日志，RCON 进回包，命令方块进它的输出。
    /// Answer whoever ran the command with plain text: chat, console log, RCON reply or the command
    /// block's output.
    pub fn reply(self, text: &str) -> Result<(), Status> {
        self.reply_json(&serde_json::Value::from(text).to_string())
    }
    /// 同 [`Self::reply`]，回一个 JSON 组件。 / As [`Self::reply`], with a JSON component.
    pub fn reply_json(self, json: &str) -> Result<(), Status> {
        let f = self.0.reply.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(json)) })
    }
    /// 谁在执行（`SENDER_*`）、权限等级、在哪里。 / Who runs it (`SENDER_*`), their level and where.
    pub fn sender_info(self) -> Result<abi::SenderInfo, Status> {
        let f = self.0.sender_info.ok_or(Status::TOO_OLD)?;
        sized(|out, size| unsafe { f(out, size) })
    }
    /// 排一条命令，不带斜杠；`None` 是控制台身份。给了 `user` 时做完来一次 `on_task(结果值, user)`。
    /// Queue a command without its slash, as the console when `None`. With `user`,
    /// `on_task(result, user)` follows once it ran.
    pub fn run_command(
        self,
        as_player: Option<Handle>,
        level: u8,
        line: &str,
        user: Option<u64>,
    ) -> Result<(), Status> {
        let f = self.0.run_command.ok_or(Status::TOO_OLD)?;
        let done = user.and_then(|user| self.task(user).call);
        let (who, line) = (as_player.unwrap_or(0), abi::Str::borrowed(line));
        result(unsafe { f(who, level, line, user.unwrap_or(0), done) })
    }
    /// 第 `index` 个权限节点和它的缺省等级，越界是 `NOT_FOUND`。任何线程，给权限插件列清单用。
    /// Permission node `index` with its default level, `NOT_FOUND` past the end. Any thread, for
    /// permission plugins to list what exists.
    pub fn permission_node_at(self, index: u32) -> Result<(String, u8), Status> {
        let f = self.0.permission_node_at.ok_or(Status::TOO_OLD)?;
        let level = std::cell::Cell::new(0);
        let node = name(|out| unsafe { f(index, out, level.as_ptr()) })?;
        Ok((node, level.get()))
    }
    /// 权限变了以后重发命令补全，`None` 是所有人。一刻合并成一次。
    /// Resend command suggestions after a permission change, `None` for everyone; merged per tick.
    pub fn refresh_commands(self, player: Option<Handle>) -> Result<(), Status> {
        let f = self.0.refresh_commands.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player.unwrap_or(0)) })
    }
}

impl Registrar {
    /// 让自己登记过的命令占住和原版重名的短名，原版那条改叫 `minecraft:<root>`。
    /// Let a command you registered take the short name of a vanilla one, which stays available as
    /// `minecraft:<root>`.
    pub fn override_command(&self, root: &str) -> Result<(), Status> {
        let f = self.api.0.override_command.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(abi::Str::borrowed(root)) })
    }
}

/// 从自己的线程回到世界用的。随便拷、随便传给别的线程；插件停用以后每次都是 `NO_CONTEXT`。
/// Your way back into the world from your own threads. Copy and send it freely; once the plugin is
/// disabled every call is `NO_CONTEXT`.
///
/// ```no_run
/// # use bamboo_plugin::{Api, Status, abi};
/// # fn fetch(api: Api) -> Result<(), Status> {
/// let remote = api.remote()?;
/// std::thread::spawn(move || {
///     // …慢慢算、联网… / …compute or fetch…
///     let _ = remote.log(abi::LOG_INFO, "算完了");
///     remote.run_global(0, 7) // 回到主控：on_task(_, 7)
/// });
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Copy)]
pub struct Remote {
    api: Api,
    handle: Handle,
}
impl Remote {
    pub(crate) fn handle(self) -> Handle {
        self.handle
    }
    /// 排一件任务，目标写法同 [`Api::schedule`]；排太多是 `REFUSED`。
    /// Schedule a task, targets as in [`Api::schedule`]; `REFUSED` when too many wait.
    pub fn schedule(self, plan: abi::TaskPlan, user: u64) -> Result<(), Status> {
        let f = self.api.0.remote_schedule.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(self.handle, plan, self.api.task(user)) })
    }
    /// 排到主控上。 / Schedule on the master.
    pub fn run_global(self, delay: u32, user: u64) -> Result<(), Status> {
        let plan = abi::TaskPlan {
            kind: abi::TASK_GLOBAL,
            delay,
            ..Default::default()
        };
        self.schedule(plan, user)
    }
    /// 写一行日志，记在本插件名下。 / Log a line under this plugin's name.
    pub fn log(self, level: u8, text: &str) -> Result<(), Status> {
        let f = self.api.0.remote_log.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(self.handle, level, abi::Str::borrowed(text)) })
    }
}

impl Api {
    /// 取一个能带到自己线程上去的 [`Remote`]，任何回调里取一次就够。
    /// Get a [`Remote`] to take to your own threads; once, in any callback.
    pub fn remote(self) -> Result<Remote, Status> {
        let f = self.0.remote.ok_or(Status::TOO_OLD)?;
        let handle = read(|out| unsafe { f(out) })?;
        Ok(Remote { api: self, handle })
    }
    /// 本线程上最近一次失败的调用叫什么、为什么，给人看的一句话，写进日志用。
    /// Which call last failed on this thread and why, as a sentence for the log.
    pub fn last_error(self) -> Result<String, Status> {
        let f = self.0.last_error.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(out) })
    }
}
