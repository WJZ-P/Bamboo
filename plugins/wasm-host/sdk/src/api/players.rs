//! 1.4 的玩家：朝向、飞行、存取，和只给一个人看的标题、侧栏、资源包。
//! 1.4 players: posture, flight, capture and restore, and titles, sidebars and packs for one viewer.
use super::ok;
use crate::{Status, Uuid, bindings};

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

/// 朝向、姿态（`VIEW_*`）、速度、延迟和眼高。
/// Rotation, posture (`VIEW_*`), motion, latency and eye height.
pub fn player_view(player: u64) -> Result<crate::PlayerView, Status> {
    ok(bindings::player_view(player))
}
/// 允许或禁止飞行，切模式不清；`speed` 是 `None` 时不改。插件停用时收回。
/// Grant or revoke flight across game modes; `None` keeps the speed. Withdrawn when the plugin is
/// disabled.
pub fn set_flight(
    player: u64,
    allowed: bool,
    flying: bool,
    speed: Option<f32>,
) -> Result<(), Status> {
    let speed = speed.unwrap_or(f32::NAN);
    ok(bindings::set_flight(player, allowed, flying, speed))
}
/// 写回 [`capture_player`](super::capture_player) 存的几部分。带位置时落地后才 `on_task`，办不成是
/// `on_retired`；死着的人 `REFUSED`，一样都不写。
///
/// Write back parts saved by [`capture_player`](super::capture_player). With a location `on_task`
/// comes after landing, `on_retired` on failure; a dead player is `REFUSED` and left untouched.
pub fn restore_player(player: u64, data: &[u8], parts: u32, user: u64) -> Result<(), Status> {
    ok(bindings::restore_player(player, data, parts, user))
}
/// 组件标题和副标题，两个都是 `None` 时只改时间。
/// Component title and subtitle; with both `None` only the times change.
pub fn title_json(
    player: u64,
    title: Option<&str>,
    subtitle: Option<&str>,
    times: TitleTimes,
) -> Result<(), Status> {
    ok(bindings::title_json(
        player,
        title.unwrap_or(""),
        subtitle.unwrap_or(""),
        times.fade_in,
        times.stay,
        times.fade_out,
    ))
}
/// 只给他看的侧栏，最多 15 行组件，不进计分板；标题是 `None` 时撤掉自己这一份。只发变了的行，可以
/// 每刻都调。
///
/// A sidebar only this player sees, up to 15 component lines, outside the scoreboard; a `None` title
/// removes yours. Only changed lines are sent, so calling it every tick is fine.
pub fn set_sidebar(player: u64, title: Option<&str>, lines: &[&str]) -> Result<(), Status> {
    let lines: Vec<_> = lines.iter().map(|line| (*line).to_owned()).collect();
    ok(bindings::set_sidebar(player, title.unwrap_or(""), &lines))
}
/// 只改经验条的样子，两样各自 `None` 是恢复真的。
/// Change only how the experience bar looks; `None` restores the real value.
pub fn show_experience(
    player: u64,
    level: Option<i32>,
    progress: Option<f32>,
) -> Result<(), Status> {
    ok(bindings::show_experience(
        player,
        level.unwrap_or(-1),
        progress.unwrap_or(-1.),
    ))
}
/// 推送资源包，回应从 `ResourcePackStatus` 事件来。
/// Push a resource pack; the reply arrives as a `ResourcePackStatus` event.
pub fn send_resource_pack(player: u64, pack: ResourcePack<'_>) -> Result<(), Status> {
    ok(bindings::send_resource_pack(
        player,
        pack.id,
        pack.url,
        pack.sha1,
        pack.required,
        pack.prompt.unwrap_or(""),
    ))
}
/// 撤掉一个资源包，`None` 撤掉全部。 / Remove one pack, or all with `None`.
pub fn remove_resource_pack(player: u64, id: Option<Uuid>) -> Result<(), Status> {
    ok(bindings::remove_resource_pack(
        player,
        id.unwrap_or_default(),
    ))
}

/// 打开不在线的人的存档。`on_task` 的第一个参数是存档句柄，用
/// [`DataTarget::player_file`](crate::DataTarget::player_file) 包起来读写；他在线时回调在他的岛上，句柄就
/// 指着他。没来过进 `on_retired`，已经有插件开着是 `BUSY`。用完要 [`close_player`]，不然别人一直打不开。
///
/// 记着句柄的那个实例出了错，宿主替它存好关掉；别的实例也用过的，留到组件停用。
///
/// Open the save of someone offline. The first argument of `on_task` is the save's handle, wrapped in
/// [`DataTarget::player_file`](crate::DataTarget::player_file) to use it; when they are online the
/// callback runs on their island and the handle means them. Ends in `on_retired` for someone who
/// never played; `BUSY` means a plugin has the save open. Finish with [`close_player`], or nobody else
/// can open it.
///
/// Should the instance holding the handle fail, the host saves and closes it; one that another
/// instance has used stays open until the component is disabled.
///
/// ```no_run
/// # use bamboo_wasm::{DataTarget, ItemCopy, Status, api};
/// # const GIFT: u64 = 1;
/// # fn command(name: &str) -> Result<(), Status> {
/// api::open_player(api::find_player(name)?.uuid, GIFT)?;
/// # Ok(())
/// # }
/// // on_task(data, GIFT)
/// # fn task(data: u64, gift: ItemCopy) -> Result<(), Status> {
/// api::give_item(DataTarget::player_file(data), gift, 1, 0)?;
/// api::close_player(data, true)
/// # }
/// ```
pub fn open_player(uuid: Uuid, user: u64) -> Result<(), Status> {
    ok(bindings::open_player(uuid, user))
}
/// 关掉 [`open_player`] 打开的存档，`save` 时写回去，否则丢掉改动。他已经进服就丢不掉了。
/// Close a save from [`open_player`], writing it when `save` and dropping the changes otherwise,
/// which is too late once they have joined.
pub fn close_player(data: u64, save: bool) -> Result<(), Status> {
    ok(bindings::close_player(data, save))
}
