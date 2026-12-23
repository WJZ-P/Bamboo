//! 不用持有任何岛也能做的事，和从自己的线程回来的入口。
//! What needs no island, and the way back from your own threads.
use super::{
    core::{Core, check},
    error::{Result, blame},
    id::PlayerId,
    island::Ticket,
    item::Stack,
    jobs::Place,
    player::{Player, Seat},
    span::Span,
    text::Text,
};
use crate::{Api, Status, abi};
use std::{fmt, marker::PhantomData, path::PathBuf};

/// 带出回调的报错里会写着它的名字。 / Named by the compile error for taking one out of its callback.
#[doc(hidden)]
pub trait OnlyInsideThisCallback {}

/// 服务端。任何回调里都有，只在这次回调里有效。
/// The server, present in every callback and valid for that callback only.
#[derive(Clone, Copy)]
pub struct Server<'a> {
    pub(super) core: &'static Core,
    // 只借给这次回调，也不能送到别的线程。 / Lent to this callback, and stays on its thread.
    lent: PhantomData<(&'a (), &'static dyn OnlyInsideThisCallback)>,
}
impl<'a> Server<'a> {
    pub(super) fn new(core: &'static Core) -> Self {
        Self {
            core,
            lent: PhantomData,
        }
    }
    /// 旧接口，全部函数都在。 / The lower-level API with every function.
    pub fn api(self) -> Api {
        self.core.api
    }
    /// 游戏刻，从世界创建算起。 / The game tick, counted since the world was created.
    pub fn tick(self) -> i64 {
        self.core.api.game_tick().unwrap_or(0)
    }
    /// 一行日志。 / A log line.
    pub fn info(self, line: impl fmt::Display) {
        self.core.log.log(abi::LOG_INFO, &line.to_string());
    }
    /// 一行警告。 / A warning.
    pub fn warn(self, line: impl fmt::Display) {
        self.core.log.log(abi::LOG_WARN, &line.to_string());
    }
    /// 一行错误。 / An error.
    pub fn error(self, line: impl fmt::Display) {
        self.core.log.log(abi::LOG_ERROR, &line.to_string());
    }
    /// 发给所有在线玩家。 / A message to everyone online.
    #[track_caller]
    pub fn broadcast(self, text: impl Into<Text>) -> Result {
        blame!(Ok(self.core.tell(0, &text.into())?))
    }
    /// 发给有这个权限的人，返回发给了几个。
    /// A message to everyone holding a permission, returning how many got it.
    #[track_caller]
    pub fn broadcast_to(self, node: &str, text: impl Into<Text>) -> Result<usize> {
        blame!({
            let (text, mut sent) = (text.into(), 0);
            for player in self.online()?.into_iter().filter(|player| player.has(node)) {
                // 刚好这时下线的不算错。 / Leaving right now is no error.
                sent += usize::from(self.core.tell(player.handle(), &text).is_ok());
            }
            Ok(sent)
        })
    }
    /// 所有在线玩家，隐身的也在，给别人看之前用 [`Player::is_hidden`] 筛掉。
    /// Everyone online, hidden players included; filter with [`Player::is_hidden`] before showing
    /// it to others.
    #[track_caller]
    pub fn online(self) -> Result<Vec<Seat<'a>>> {
        blame!({
            let rows = self.core.api.online_players()?;
            Ok(rows.into_iter().map(|row| self.seat(row)).collect())
        })
    }
    fn seat(self, row: abi::PlayerRef) -> Seat<'a> {
        Player::known(self, row.player, row.uuid.into())
    }
    /// 这名玩家，不在线是 `None`。 / This player, `None` when offline.
    pub fn player(self, id: PlayerId) -> Option<Seat<'a>> {
        let row = self.core.api.player_by_uuid(id.uuid()).ok()?;
        (row.player != 0).then(|| self.seat(row))
    }
    /// 按名字找在线玩家，不分大小写。 / Finds an online player by name, ignoring case.
    pub fn find(self, name: &str) -> Option<Seat<'a>> {
        let row = self.core.api.find_player(name).ok()?;
        (row.player != 0).then(|| self.seat(row))
    }
    /// 按名字找来过的人，在不在线都行。只认本服见过的，不去联网查。
    /// Finds anyone who has been here by name, online or not. It never asks the network.
    pub fn known(self, name: &str) -> Option<PlayerId> {
        let row = self.core.api.find_player(name).ok()?;
        PlayerId::from(row.uuid).some()
    }
    /// 来过的人最近的名字。 / The latest name of someone who has been here.
    pub fn name_of(self, id: PlayerId) -> Option<String> {
        self.core.api.known_name(id.uuid()).ok()
    }
    /// 造一件东西，`item` 是注册名。 / Makes an item from its registry key.
    #[track_caller]
    pub fn item(self, item: &str, count: i32) -> Result<Stack<'a>> {
        blame!({
            let api = self.core.api;
            let id = api.registry_id(abi::REGISTRY_ITEM, item)?;
            Ok(Stack::new(self, api.new_item(id, count)?))
        })
    }
    /// 占住一片区块不卸载，`radius` 0 就这一块；里面照常刻方块和实体。区块还在路上，要等到齐用
    /// [`Flow::load`](super::Flow::load)。
    ///
    /// Keeps chunks loaded and ticking, radius 0 for this one. They may still be on their way;
    /// [`Flow::load`](super::Flow::load) waits for them.
    #[track_caller]
    pub fn keep_loaded(
        self,
        dim: super::Dimension,
        chunk: [i32; 2],
        radius: i32,
    ) -> Result<Ticket> {
        blame!({
            let ([x, z], level) = (chunk, abi::TICKET_ENTITIES);
            let api = self.core.api;
            let id = api.acquire_chunk_ticket_at(dim.handle(), x, z, radius, level, false)?;
            Ok(Ticket::new(self.core, id))
        })
    }
    /// TPS、每刻耗时、人数和岛数。
    /// TPS, tick times, players and islands.
    #[track_caller]
    pub fn metrics(self) -> Result<abi::ServerMetrics> {
        blame!(Ok(self.core.api.server_metrics()?))
    }
    /// 排一条命令，以控制台身份执行，不带斜杠。1.4 的 `run_command`，服务端没接上时返回错误。
    /// Queues a command as the console, without its slash. Uses 1.4 `run_command` and fails where
    /// the server does not provide it.
    #[track_caller]
    pub fn run_command(self, line: &str) -> Result {
        blame!(Ok(self.core.api.run_command(None, 4, line, None)?))
    }
    /// 插件目录，放配置。 / The plugin's directory, for settings.
    pub fn dir(self) -> PathBuf {
        self.core.registrar.plugin_dir().to_owned()
    }
    /// 取一个能带到自己线程上的入口，取一次就够。1.4 的 `remote`，服务端没接上时返回错误。
    /// A way back for your own threads; once is enough. Uses 1.4 `remote` and fails where the
    /// server does not provide it.
    #[track_caller]
    pub fn remote(self) -> Result<Remote> {
        blame!(Ok(Remote {
            core: self.core,
            handle: self.core.api.remote()?.handle(),
        }))
    }
    /// 控制台语言的一句，见 [`Messages`](super::Messages)；给玩家看的用 [`Player::phrase`]。
    /// A phrase in the console's language, see [`Messages`](super::Messages). For players use
    /// [`Player::phrase`].
    pub fn phrase(self, key: &str, args: &[(&str, Text)]) -> Text {
        self.core.phrase(0, key, args)
    }
    /// 一段时长写成人看的样子，用这名玩家的语言，`None` 是控制台：「1 天 12 小时」。
    /// A length of time as people read it, in this player's language or the console's for `None`:
    /// "1 day 12 hours".
    pub fn span(self, span: Span, reader: Option<PlayerId>) -> Text {
        let reader = reader.map_or(0, |id| self.core.handle(id));
        span.show(self.core, reader)
    }
}

/// 从自己的线程回到世界，可以随便拷、随便传。插件停用以后每次都返回错误。
/// The way back into the world from your own threads. Copy and send it freely; every call fails
/// once the plugin is disabled.
#[derive(Clone, Copy)]
pub struct Remote {
    core: &'static Core,
    handle: abi::Handle,
}
impl Remote {
    /// 一行日志，记在本插件名下。 / A log line under this plugin's name.
    #[track_caller]
    pub fn info(self, line: impl fmt::Display) -> Result {
        blame!({
            let line = line.to_string();
            let log = self.core.host().remote_log.ok_or(Status::TOO_OLD)?;
            let line = abi::Str::borrowed(&line);
            Ok(check(unsafe { log(self.handle, abi::LOG_INFO, line) })?)
        })
    }
    /// 到主控上去做。 / Continues on the master.
    pub fn global(self) -> super::Schedule<'static, super::jobs::Everywhere> {
        self.schedule(super::jobs::Everywhere)
    }
    /// 到这名玩家的岛上去做。 / Continues on this player's island.
    pub fn with(self, player: PlayerId) -> super::Schedule<'static, super::jobs::With> {
        self.schedule(super::jobs::With(player))
    }
    /// 到拥有这个区块的岛上去做。 / Continues on the island owning this chunk.
    pub fn at(
        self,
        dim: super::Dimension,
        chunk: [i32; 2],
    ) -> super::Schedule<'static, super::jobs::At> {
        self.schedule(super::jobs::At(dim, chunk))
    }
    fn schedule<T: Place>(self, place: T) -> super::Schedule<'static, T> {
        super::Schedule::new(self.core, place, Some(self.handle))
    }
}
