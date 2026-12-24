//! 1.4 的玩家、名单，和只给一个人看的标题、侧栏、资源包。
//! 1.4 players, the roster, and titles, sidebars and resource packs for one viewer.
use crate::{
    Api, Status,
    abi::{self, DataTarget, Handle, Uuid},
    context::{bytes, list, name, optional, read, result, rows, sized},
};

/// 标题停留的时间，单位是刻，-1 不改。 / Title times in ticks; -1 keeps the current value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TitleTimes {
    /// 淡入。 / Fade in.
    pub fade_in: i32,
    /// 停留。 / Stay.
    pub stay: i32,
    /// 淡出。 / Fade out.
    pub fade_out: i32,
}
impl TitleTimes {
    /// 三样都不改。 / Keep all three.
    pub const KEEP: Self = Self {
        fade_in: -1,
        stay: -1,
        fade_out: -1,
    };
}
impl Default for TitleTimes {
    fn default() -> Self {
        Self::KEEP
    }
}

/// 要推送的资源包。 / A resource pack to push.
#[derive(Clone, Copy, Debug, Default)]
pub struct ResourcePack<'a> {
    /// 自己定的编号，以后用它撤掉。 / Your identifier, used to remove it later.
    pub id: Uuid,
    /// `http://` 或 `https://` 的下载地址。 / An `http://` or `https://` URL.
    pub url: &'a str,
    /// 小写的 40 位十六进制，不知道就留空。 / 40 lowercase hex digits, or empty when unknown.
    pub sha1: &'a str,
    /// 不接受就断开。 / Disconnect the player when declined.
    pub required: bool,
    /// 询问时显示的 JSON 组件。 / JSON component shown with the prompt.
    pub prompt: Option<&'a str>,
}

/// 任何线程都能问的名单。 / The roster, readable on any thread.
///
/// ```no_run
/// # use bamboo_plugin::{Api, Status, abi};
/// fn locales(api: Api) -> Result<Vec<String>, Status> {
///     api.online_players()?
///         .into_iter()
///         .map(|who| api.player_text(who.player, abi::PLAYER_TEXT_LANGUAGE))
///         .collect()
/// }
/// ```
impl Api {
    /// 语言（`zh_cn`）、地址、连接时填的域名或客户端品牌，`what` 是 `PLAYER_TEXT_*`。任何线程；
    /// 人不在线是 `NOT_FOUND`。
    ///
    /// Language (`zh_cn`), address, host name used to connect or client brand, chosen by
    /// `PLAYER_TEXT_*`. Any thread; `NOT_FOUND` when offline.
    pub fn player_text(self, player: Handle, what: u8) -> Result<String, Status> {
        let f = self.0.player_text.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(player, what, out) })
    }
    /// 全部在线玩家，隐身的也在，`hidden` 里是他的 `HIDE_*`，显示不显示由你定。任何线程。
    /// Everyone online, hidden players included with their `HIDE_*` bits in `hidden`; whether to
    /// show them is up to you. Any thread.
    pub fn online_players(self) -> Result<Vec<abi::PlayerRef>, Status> {
        let f = self.0.online_players.ok_or(Status::TOO_OLD)?;
        rows(|out, n, count| unsafe { f(out, n, count) })
    }
    /// 按名字找人：先在线的（不分大小写），再来过的；离线时 `player` 是 0。不联网，任何线程。
    /// Find by name: online first, ignoring case, then anyone seen before with `player` zero.
    /// Never uses the network. Any thread.
    pub fn find_player(self, player: &str) -> Result<abi::PlayerRef, Status> {
        let f = self.0.find_player.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(abi::Str::borrowed(player), out) })
    }
    /// 按 UUID 找人，没来过是 `NOT_FOUND`。任何线程。
    /// Find by UUID; `NOT_FOUND` when never seen. Any thread.
    pub fn player_by_uuid(self, uuid: Uuid) -> Result<abi::PlayerRef, Status> {
        let f = self.0.player_by_uuid.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(uuid, out) })
    }
    /// 来过的人最近一次用的名字。任何线程。 / The name last used by someone seen before. Any thread.
    pub fn known_name(self, uuid: Uuid) -> Result<String, Status> {
        let f = self.0.known_name.ok_or(Status::TOO_OLD)?;
        name(|out| unsafe { f(uuid, out) })
    }
}

impl Api {
    /// 朝向、姿态（`VIEW_*`）、速度、延迟和眼高。能用 [`Self::player`] 的回调都能用。
    /// Rotation, posture (`VIEW_*`), motion, latency and eye height, wherever [`Self::player`] works.
    pub fn player_view(self, player: Handle) -> Result<abi::PlayerView, Status> {
        let f = self.0.player_view.ok_or(Status::TOO_OLD)?;
        sized(|out, size| unsafe { f(player, out, size) })
    }
    /// 切到 0–8 的快捷栏，照发 `HeldSlotChange`。
    /// Select hotbar slot 0-8, asking `HeldSlotChange` listeners.
    pub fn set_held_slot(self, player: Handle, slot: i32) -> Result<(), Status> {
        let f = self.0.set_held_slot.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, slot) })
    }
    /// 允许或禁止飞行，切模式不清；`speed` 是 `None` 时不改。插件停用时收回。
    /// Grant or revoke flight across game modes; `None` keeps the speed. Withdrawn when the
    /// plugin is disabled.
    pub fn set_flight(
        self,
        player: Handle,
        allowed: bool,
        flying: bool,
        speed: Option<f32>,
    ) -> Result<(), Status> {
        let f = self.0.set_flight.ok_or(Status::TOO_OLD)?;
        let speed = speed.unwrap_or(f32::NAN);
        result(unsafe { f(player, allowed.into(), flying.into(), speed) })
    }
    /// 让死亡界面上的人马上重生，`None` 按官方规则找地方；没死是 `REFUSED`。
    /// Respawn someone on the death screen, by the vanilla rules when `None`; `REFUSED` when alive.
    pub fn respawn(self, player: Handle, at: Option<abi::Location>) -> Result<(), Status> {
        let f = self.0.respawn.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, optional(&at)) })
    }
    /// 玩家或生物身上的全部状态效果。 / Every status effect on a player or mob.
    pub fn effects(self, target: DataTarget) -> Result<Vec<abi::MobEffect>, Status> {
        let f = self.0.effects.ok_or(Status::TOO_OLD)?;
        rows(|out, n, count| unsafe { f(target, out, n, count) })
    }
    /// 把 `PART_*` 指定的几部分存成一段字节，能直接写进持久键或文件，以后交给
    /// [`Self::restore_player`]。带背包时先关掉他开着的窗口。通常几千字节，一盒写满的书就有几兆：
    /// 持久键最多 2 MiB，装不下的写文件；超过 100 MiB 的读不回来，当场 `REFUSED`。
    ///
    /// Save the `PART_*` parts as bytes you can keep in a persistent key or file and later hand to
    /// [`Self::restore_player`]. Including the inventory first closes the open window. Usually a few
    /// kilobytes, but one box of full books takes megabytes: a persistent key holds 2 MiB, so keep
    /// larger ones in a file. Beyond 100 MiB it could not be read back and is `REFUSED` at once.
    pub fn capture_player(self, player: Handle, parts: u32) -> Result<Vec<u8>, Status> {
        let f = self.0.capture_player.ok_or(Status::TOO_OLD)?;
        bytes(|out| unsafe { f(player, parts, out) })
    }
    /// 写回 [`Self::capture_player`] 存的几部分。带位置时落地后才 `on_task`，办不成是 `on_retired`；
    /// 死着的人 `REFUSED`，一样都不写。
    ///
    /// Write back parts saved by [`Self::capture_player`]. With a location `on_task` comes after
    /// landing, `on_retired` on failure; a dead player is `REFUSED` and left untouched.
    pub fn restore_player(
        self,
        player: Handle,
        data: &[u8],
        parts: u32,
        user: u64,
    ) -> Result<(), Status> {
        let f = self.0.restore_player.ok_or(Status::TOO_OLD)?;
        let task = self.task(user);
        let data = abi::Bytes::borrowed(data);
        result(unsafe { f(player, data, parts, user, task.call, task.retired) })
    }
    /// 床或重生锚记下的点，没有是 `NOT_FOUND`。 / The bed or anchor spawn; `NOT_FOUND` without one.
    pub fn player_spawn(self, player: Handle) -> Result<abi::SpawnPoint, Status> {
        let f = self.0.player_spawn.ok_or(Status::TOO_OLD)?;
        read(|out| unsafe { f(player, out) })
    }
    /// 设置个人重生点，`None` 清掉；`forced` 时不要求那里有床。
    /// Set the personal spawn, `None` to clear it; `forced` works without a bed there.
    pub fn set_player_spawn(
        self,
        player: Handle,
        at: Option<abi::SpawnPoint>,
        forced: bool,
    ) -> Result<(), Status> {
        let f = self.0.set_player_spawn.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, optional(&at), forced.into()) })
    }
    /// 打开不在线的人的存档。`on_task` 的第一个参数是存档句柄，配 [`DataTarget::player_file`] 用；
    /// 他在线时回调在他的岛上。没来过进 `on_retired`，已经有插件开着是
    /// `BUSY`，句柄给了别的插件也用不了。用完要 [`Self::close_player`]。
    ///
    /// Open the save of someone offline. The first argument of `on_task` is the save's handle for
    /// [`DataTarget::player_file`]; when online the callback runs on their island. Ends in
    /// `on_retired` for someone who never played, and `BUSY` means a plugin has the save open. The
    /// handle is of no use to other plugins.
    /// Finish with [`Self::close_player`].
    pub fn open_player(self, uuid: Uuid, user: u64) -> Result<(), Status> {
        let f = self.0.open_player.ok_or(Status::TOO_OLD)?;
        let task = self.task(user);
        result(unsafe { f(uuid, user, task.call, task.retired) })
    }
    /// 关掉 [`Self::open_player`] 打开的存档，`save` 时写回去，否则丢掉改动。他已经进服就丢不掉了。
    /// Close a save from [`Self::open_player`], writing it when `save` and dropping the changes
    /// otherwise, which is too late once they have joined.
    pub fn close_player(self, data: Handle, save: bool) -> Result<(), Status> {
        let f = self.0.close_player.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(data, save.into()) })
    }
}

/// 发给一个人的包。他不在本岛时宿主自己送过去，返回 `OK`；已经离线是 `GONE`。
/// Packets for one player. The host forwards them to another island and answers `OK`; `GONE`
/// means the player left.
///
/// ```no_run
/// # use bamboo_plugin::{Api, Status, TitleTimes};
/// # fn show(api: Api, player: u64) -> Result<(), Status> {
/// let times = TitleTimes { fade_in: 5, stay: 40, fade_out: 10 };
/// api.title_json(player, Some(r#"{"text":"3","color":"gold"}"#), None, times)?;
/// api.set_sidebar(player, Some(r#""一号竞技场""#), &[r#""剩余 4 人""#, r#""用时 02:15""#])
/// # }
/// ```
impl Api {
    /// 组件标题和副标题，两个都是 `None` 时只改时间。
    /// Component title and subtitle; with both `None` only the times change.
    pub fn title_json(
        self,
        player: Handle,
        title: Option<&str>,
        subtitle: Option<&str>,
        times: TitleTimes,
    ) -> Result<(), Status> {
        let f = self.0.title_json.ok_or(Status::TOO_OLD)?;
        let text = |line: Option<&str>| abi::Str::borrowed(line.unwrap_or(""));
        let (title, subtitle) = (text(title), text(subtitle));
        result(unsafe {
            f(
                player,
                title,
                subtitle,
                times.fade_in,
                times.stay,
                times.fade_out,
            )
        })
    }
    /// 清掉标题，`reset` 时连时间一起还原。 / Clear the title, with its times when `reset`.
    pub fn clear_title(self, player: Handle, reset: bool) -> Result<(), Status> {
        let f = self.0.clear_title.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, reset.into()) })
    }
    /// 动作栏组件。 / An action bar component.
    pub fn action_bar_json(self, player: Handle, text: &str) -> Result<(), Status> {
        let f = self.0.action_bar_json.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, abi::Str::borrowed(text)) })
    }
    /// 用组件写原因踢人。 / Disconnect with a component reason.
    pub fn kick_json(self, player: Handle, reason: &str) -> Result<(), Status> {
        let f = self.0.kick_json.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, abi::Str::borrowed(reason)) })
    }
    /// 只给他看的侧栏，最多 15 行组件，不进计分板；标题是 `None` 时撤掉自己这一份。只发变了的行，
    /// 可以每刻都调。
    ///
    /// A sidebar only this player sees, up to 15 component lines, outside the scoreboard; a `None`
    /// title removes yours. Only changed lines are sent, so calling it every tick is fine.
    pub fn set_sidebar(
        self,
        player: Handle,
        title: Option<&str>,
        lines: &[&str],
    ) -> Result<(), Status> {
        let f = self.0.set_sidebar.ok_or(Status::TOO_OLD)?;
        let title = abi::Str::borrowed(title.unwrap_or(""));
        let lines: Vec<_> = lines.iter().map(|line| abi::Str::borrowed(line)).collect();
        let (ptr, count) = list(&lines)?;
        result(unsafe { f(player, title, ptr, count) })
    }
    /// 只改经验条的样子，两样各自 `None` 是恢复真的。
    /// Change only how the experience bar looks; `None` restores the real value.
    pub fn show_experience(
        self,
        player: Handle,
        level: Option<i32>,
        progress: Option<f32>,
    ) -> Result<(), Status> {
        let f = self.0.show_experience.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, level.unwrap_or(-1), progress.unwrap_or(-1.)) })
    }
    /// 推送资源包，回应从 `ResourcePackStatus` 事件来。
    /// Push a resource pack; the reply arrives as a `ResourcePackStatus` event.
    pub fn send_resource_pack(self, player: Handle, pack: ResourcePack<'_>) -> Result<(), Status> {
        let f = self.0.send_resource_pack.ok_or(Status::TOO_OLD)?;
        result(unsafe {
            f(
                player,
                pack.id,
                abi::Str::borrowed(pack.url),
                abi::Str::borrowed(pack.sha1),
                pack.required.into(),
                abi::Str::borrowed(pack.prompt.unwrap_or("")),
            )
        })
    }
    /// 撤掉一个资源包，`None` 撤掉全部。 / Remove one pack, or all with `None`.
    pub fn remove_resource_pack(self, player: Handle, id: Option<Uuid>) -> Result<(), Status> {
        let f = self.0.remove_resource_pack.ok_or(Status::TOO_OLD)?;
        result(unsafe { f(player, id.unwrap_or_default()) })
    }
}
