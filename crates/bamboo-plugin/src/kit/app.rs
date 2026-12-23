//! 插件入口和登记。登记都在 `load` 里声明，先攒着，`load` 返回后按顺序一起交给宿主，出错一次报全。
//! The plugin's entry and what it declares. Everything is declared in `load`, gathered, and handed
//! to the host in order once `load` returns, so all mistakes are reported at once.
#[cfg(feature = "config")]
use super::config::{Config, Live};
use super::{
    coins::Coins,
    command::IntoCommand,
    core::{Core, check, guard},
    error::{Error, Outcome, Result, ResultExt, blame},
    event::{Act, Bound, EventType, Look, On, Relaxed, Seen, listener},
    item::{Icon, ItemDef},
    menu,
    messages::Messages,
    saved::Saved,
    server::Server,
    store::{Cooldown, IslandState, Joined, PlayerMap, Stored, joined},
};
use crate::{Api, Entries, PermissionPlayer, Registrar, Status, abi};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    any::{Any, type_name},
    mem::ManuallyDrop,
    path::{Path, PathBuf},
    sync::{
        Arc, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

/// 一个插件。状态由各岛同时访问，所以要 `Send + Sync`，处理函数只拿 `&self`。
/// A plugin. Islands use its state at the same time, so it is `Send + Sync` and handlers only get
/// `&self`.
#[diagnostic::on_unimplemented(
    message = "`{Self}` 不是插件 / is not a plugin",
    label = "这里要写插件类型；闭包的第一个参数写 `&Self` / expected the plugin's type; closures take `&Self` first",
    note = "给它写 `impl Plugin for {Self}`，再用 `plugin!({Self})` 导出 / write `impl Plugin for {Self}` and export it with `plugin!({Self})`"
)]
pub trait Plugin: Send + Sync + Sized + 'static {
    /// 读配置、声明处理函数、造出插件状态。返回 `Err` 时服务端不会启动。
    /// Reads settings, declares handlers and creates the state. `Err` keeps the server from
    /// starting.
    fn load(app: &mut App<Self>) -> Result<Self>;
    /// 世界就绪，第一刻之前。返回 `Err` 时插件停用。
    /// The world is ready and the first tick is next. `Err` disables the plugin.
    fn enable(&self, _: Server<'_>) -> Result {
        Ok(())
    }
    /// 正常关服，最后一次存盘之前。这时已经碰不到玩家，任务和流程也不会再跑；[`Saved`] 在这之后自己写完。
    /// A normal shutdown, before the last save. Players are out of reach and no task or flow runs
    /// any more; [`Saved`] finishes writing right after this.
    fn disable(&self, _: Server<'_>) -> Result {
        Ok(())
    }
    /// 开发重启前留下想带过去的状态，空的是不带。普通关服不调用。
    /// State to carry over a dev restart, empty for none. A normal shutdown does not ask.
    fn save_dev_state(&self) -> Vec<u8> {
        Vec::new()
    }
    /// 开发重启后收到 [`Self::save_dev_state`] 留下的，在 [`Self::load`] 之后。
    /// Receives what [`Self::save_dev_state`] left, after [`Self::load`] of a dev restart.
    fn restore_dev_state(&mut self, _: &[u8]) {}
}

/// 同一种事件的处理顺序，低的先跑，高的说了算。
/// The order of handlers for one event: lower runs first, higher has the last word.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Priority {
    /// 最先。 / First.
    Lowest,
    /// 靠前。 / Early.
    Low,
    /// 缺省。 / The default.
    #[default]
    Normal,
    /// 靠后。 / Late.
    High,
    /// 最后一个还能改结果的。 / The last that may still change the outcome.
    Highest,
}

/// 登记时把地址交给了宿主的记录。用 `Arc` 放，搬动它不会让那个地址失效。
/// A record whose address the host holds. Kept in an `Arc`, so moving it leaves the address valid.
pub(super) type Record = Arc<dyn Any + Send + Sync>;
/// 刚声明的监听器，可以接着调顺序。 / A listener just declared, whose order can still be set.
pub struct Listen {
    kind: u16,
    priority: u8,
    skip: bool,
    regions: bool,
    name: &'static str,
    call: abi::ListenerFn,
    user: u64,
    bound: Record,
}
impl Listen {
    /// 处理顺序。对 [`App::watch`] 登记的观察者没有作用。
    /// Its place in the order. Observers from [`App::watch`] always come last.
    pub fn priority(&mut self, priority: Priority) -> &mut Self {
        if self.priority != abi::MONITOR {
            self.priority = priority as u8;
        }
        self
    }
    /// 前面已经取消的就不再叫我。宿主直接跳过，不进插件。
    /// Skips events already cancelled, without entering the plugin at all.
    pub fn skip_cancelled(&mut self) -> &mut Self {
        self.skip = true;
        self
    }
    /// 只要发生在自己圈过的地方（[`Server::region`]）的，圈外一点开销都没有；只能用在带坐标的事件上。
    /// Only events inside areas you marked with [`Server::region`], at no cost outside them; for
    /// events with a position.
    pub fn in_regions(&mut self) -> &mut Self {
        self.regions = true;
        self
    }
    fn register(&self, core: &Core) -> Result<(), Status> {
        let host = core.host();
        let listen = match self.regions {
            true => host.listen_in,
            false => host.listen,
        };
        let listen = listen.ok_or(Status::TOO_OLD)?;
        let (kind, flags) = (self.kind, self.skip.into());
        check(unsafe { listen(kind, self.priority, flags, Some(self.call), self.user) })
    }
}

type Provider<P> = Box<dyn Fn(&P, PermissionPlayer<'_>, &str) -> Option<bool> + Send + Sync>;

/// 只在 `load` 期间存在的登记入口。 / Where things are declared, present only during `load`.
pub struct App<P> {
    core: &'static Core,
    listeners: Vec<Listen>,
    commands: Vec<super::Command<P>>,
    nodes: Vec<(String, u8)>,
    provider: Option<Provider<P>>,
    merges: Vec<(u64, Arc<Joined>)>,
    states: usize,
}
impl<P: Plugin> App<P> {
    /// 订阅一种事件，类型由处理函数的参数决定。
    ///
    /// 处理函数写成 `fn(&self, e: On<PlayerJoin>) -> Result`，或者同样形状的闭包。
    ///
    /// Listens to the event named by the handler's parameter, a `fn(&self, e: On<PlayerJoin>) ->
    /// Result` or a closure of that shape.
    pub fn on<E, O, F>(&mut self, handler: F) -> &mut Listen
    where
        E: Relaxed,
        O: Outcome,
        F: Fn(&P, On<'_, E>) -> O + Send + Sync + 'static,
    {
        self.listen::<E, Act, O, F>(handler, Priority::Normal as u8)
    }
    /// 订阅会让整个实体阶段改成单线程精确执行的事件（骑乘、羊染色和长毛、生物施法这类）。
    /// Listens to an event that makes islands tick their entities precisely on one thread, such as
    /// riding, sheep changing their wool and mobs casting spells.
    pub fn on_precise<E, O, F>(&mut self, handler: F) -> &mut Listen
    where
        E: EventType,
        O: Outcome,
        F: Fn(&P, On<'_, E>) -> O + Send + Sync + 'static,
    {
        self.listen::<E, Act, O, F>(handler, Priority::Normal as u8)
    }
    /// 只看最终结果，排在所有监听器后面。 / Observes the final outcome after every listener.
    pub fn watch<E, O, F>(&mut self, handler: F) -> &mut Listen
    where
        E: Relaxed,
        O: Outcome,
        F: Fn(&P, Seen<'_, E>) -> O + Send + Sync + 'static,
    {
        self.listen::<E, Look, O, F>(handler, abi::MONITOR)
    }
    fn listen<E, M, O, F>(&mut self, handler: F, priority: u8) -> &mut Listen
    where
        E: EventType,
        M: 'static,
        O: Outcome,
        F: Fn(&P, On<'_, E, M>) -> O + Send + Sync + 'static,
    {
        let bound = Arc::new(Bound {
            core: self.core,
            handler,
            name: type_name::<F>(),
            strikes: AtomicU32::new(0),
        });
        self.listeners.push(Listen {
            kind: E::KIND,
            priority,
            skip: false,
            regions: false,
            name: E::NAME,
            call: listener::<P, E, M, F, O>,
            user: Arc::as_ptr(&bound) as u64,
            bound,
        });
        self.listeners.last_mut().expect("just pushed")
    }
    /// 登记一条命令，见 [`cmd`](super::cmd)。 / Registers a command, see [`cmd`](super::cmd).
    pub fn command(&mut self, command: impl IntoCommand<P>) {
        self.commands.push(command.into_command());
    }
    /// 声明一个权限节点和它的缺省等级。命令上写过的不用再声明。
    /// Declares a permission node and its default level. Those written on commands need none.
    pub fn permission(&mut self, node: impl Into<String>, level: u8) {
        self.nodes.push((node.into(), level));
    }
    /// 由本插件回答「谁有什么权限」，全服只能有一个。返回 `None` 是没意见，按声明的缺省等级算。
    /// Answers who holds which permission, for one plugin on the server. `None` has no opinion and
    /// leaves it to the declared default level.
    pub fn permission_provider(
        &mut self,
        answer: impl Fn(&P, PermissionPlayer<'_>, &str) -> Option<bool> + Send + Sync + 'static,
    ) {
        self.provider = Some(Box::new(answer));
    }
    /// 读配置。文件不存在就先把 `default` 原样写下去，注释都在；升级后 `default` 里新加的选项连同注释
    /// 补进去，服主写的不动。补了什么、不认识哪一项写进日志。规矩见 [`settings::load`](crate::settings::load)。
    ///
    /// Reads settings from the plugin's directory. A missing file is first written as `default`,
    /// comments and all; after an upgrade the options new in `default` are added with their comments,
    /// leaving what the owner wrote alone. The log says what was added and which options are unknown.
    /// The rules are those of [`settings::load`](crate::settings::load).
    #[cfg(feature = "config")]
    #[track_caller]
    pub fn config<T: Config>(&mut self, file: &str, default: &str) -> Result<Live<T>> {
        blame!(Live::open_in(
            self.dir().join(file),
            default,
            Some(self.core.log)
        ))
    }
    /// 按语言的文字，每种语言一份 TOML：`app.messages(&[("zh_cn", include_str!("zh_cn.toml")), ..])`。
    /// 文件在 `lang/<语言>.toml`，服主可以改，写法见 [`Messages`]。
    ///
    /// Text by language, one TOML each: `app.messages(&[("en_us", include_str!("en_us.toml")), ..])`.
    /// They live at `lang/<language>.toml` for owners to edit; see [`Messages`].
    #[cfg(feature = "config")]
    #[track_caller]
    pub fn messages(&mut self, languages: &[(&str, &str)]) -> Result<Messages> {
        blame!({
            let messages = Messages::open(self.dir(), languages)?;
            self.phrases(messages.clone())?;
            Ok(messages)
        })
    }
    /// 用 [`Messages::fixed`] 造的文字，不出文件。 / Text made by [`Messages::fixed`], without files.
    #[track_caller]
    pub fn phrases(&mut self, messages: Messages) -> Result {
        blame!(self.core.phrases.set(messages).map_err(|_| {
            Error::new("文字只能登记一次，几种语言写在一起 / messages are declared once, with every language together")
        }))
    }
    /// 自己管的一种货币，`decimals` 是小数位数，定了不能改。启用时打开，打不开就启用不了；
    /// 用法见 [`Currency`](crate::Currency)。
    ///
    /// A currency this plugin manages, with decimals that can never change. It opens when the
    /// plugin is enabled, which fails if it cannot. See [`Currency`](crate::Currency).
    pub fn currency(&mut self, name: &str, decimals: u8) -> Coins {
        self.coins(name, move |api, name| {
            crate::Currency::open(api, name, decimals)
        })
    }
    /// 别的插件管的货币，那个插件要写在 `plugin.toml` 的依赖里，才会先启用。余额随便看，付款要它先
    /// [`share_with`](crate::Currency::share_with)。
    ///
    /// A currency another plugin manages. Name that plugin as a dependency in `plugin.toml`, so that
    /// it is enabled first. Anyone may read balances; paying needs its
    /// [`share_with`](crate::Currency::share_with).
    pub fn currency_of_another(&mut self, name: &str) -> Coins {
        self.coins(name, crate::Currency::find)
    }
    fn coins(
        &mut self,
        name: &str,
        open: impl FnOnce(Api, &str) -> std::result::Result<crate::Currency, crate::PayError>
        + Send
        + 'static,
    ) -> Coins {
        let (coins, name) = (Coins::default(), name.to_owned());
        let seat = coins.clone();
        let mut all = self
            .core
            .openings
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        all.push(Box::new(move |api| {
            let found = open(api, &name).context(format!("货币 / currency {name}"))?;
            seat.set(found);
            Ok(())
        }));
        coins
    }
    /// 每名在线玩家一份的临时数据，下线自动清掉。
    /// A value per online player, cleared when they quit.
    pub fn player_map<T: Send + 'static>(&mut self) -> PlayerMap<T> {
        let map = PlayerMap::default();
        let all = map.clone();
        let mut forget = self
            .core
            .forget
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        forget.push(Box::new(move |player| drop(all.forget(player))));
        map
    }
    /// 冷却时间，单位是游戏刻。重进服不会清零。 / A cooldown in ticks, which a rejoin keeps.
    pub fn cooldown(&mut self, ticks: u32) -> Cooldown {
        Cooldown::new(ticks)
    }
    /// 跟着玩家存档走的一项数据，`key` 在本插件里别重名。
    /// A record saved with each player; `key` is unique within the plugin.
    pub fn stored<T>(&mut self, key: impl Into<String>) -> Stored<T> {
        Stored::new(key.into())
    }
    /// 插件自己的数据，存成插件目录里的 `<name>.json`。读不懂时返回错误，文件不动，等服主来看。
    /// The plugin's own data in `<name>.json` of its directory. An unreadable file is an error and
    /// stays as it is for the owner to look at.
    #[track_caller]
    pub fn saved<T>(&mut self, name: &str) -> Result<Saved<T>>
    where
        T: Serialize + DeserializeOwned + Default + Clone + Send + Sync + 'static,
    {
        blame!(Saved::open(self.core, self.json(self.dir(), name), false))
    }
    /// 同上，但读不懂的文件另存成 `<name>.json.bad`，从空的开始；给丢了也不要紧的数据用。
    /// As above, but an unreadable file is kept as `<name>.json.bad` for a fresh start; for data
    /// that can be lost.
    #[track_caller]
    pub fn saved_or_new<T>(&mut self, name: &str) -> Result<Saved<T>>
    where
        T: Serialize + DeserializeOwned + Default + Clone + Send + Sync + 'static,
    {
        blame!(Saved::open(self.core, self.json(self.dir(), name), true))
    }
    /// 同 [`Self::saved`]，但跟着世界走，备份、换世界都带着它，领地这类放这里。世界不存盘时
    /// 返回错误。
    ///
    /// As [`Self::saved`], but inside the world, so backups and world changes carry it; for claims
    /// and the like. An error when the world itself is not saved.
    #[track_caller]
    pub fn saved_in_world<T>(&mut self, name: &str) -> Result<Saved<T>>
    where
        T: Serialize + DeserializeOwned + Default + Clone + Send + Sync + 'static,
    {
        blame!({
            let dir = self.core.api.world_directory()?;
            Saved::open(self.core, self.json(&dir, name), false)
        })
    }
    fn json(&self, dir: &Path, name: &str) -> PathBuf {
        dir.join(format!("{name}.json"))
    }
    /// 每座岛一份的数据，见 [`IslandState`]。 / A value per island, see [`IslandState`].
    pub fn island_state<T: Serialize + DeserializeOwned + Default>(&mut self) -> IslandState<T> {
        self.states += 1;
        IslandState::new(self.states - 1)
    }
    /// 同上，两座岛并成一座时用 `join` 合成一份。
    /// As above, with `join` combining the values when two islands become one.
    pub fn island_state_merged<T: Serialize + DeserializeOwned + Default + 'static>(
        &mut self,
        join: impl Fn(T, T) -> T + Send + Sync + 'static,
    ) -> IslandState<T> {
        let state = self.island_state::<T>();
        let joined = Joined {
            core: self.core,
            join: Box::new(move |kept, dropped| {
                let read = |json| serde_json::from_str::<T>(json);
                Ok(serde_json::to_string(&join(read(kept)?, read(dropped)?))?)
            }),
        };
        self.merges.push((state.slot(), Arc::new(joined)));
        state
    }
    /// 自己的一种物品，`name` 在本插件里别重名，定下来就别改：发出去的物品靠它认。
    /// An item kind of your own. `name` is unique within the plugin and stays the same for good, as
    /// items already handed out are recognised by it.
    pub fn item(&mut self, name: impl Into<String>, icon: Icon) -> ItemDef {
        ItemDef::new(self.id(), name.into(), icon)
    }
    /// 插件的编号，就是它的目录名。 / The plugin's id, which is the name of its directory.
    pub fn id(&self) -> String {
        let name = self.dir().file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }
    /// 插件目录。 / The plugin's directory.
    pub fn dir(&self) -> &Path {
        self.core.registrar.plugin_dir()
    }
    /// 服务端，写日志、查注册表用；这时世界还没打开。
    /// The server, for logging and registries; the world is not open yet.
    pub fn server(&self) -> Server<'_> {
        Server::new(self.core)
    }
    /// 旧接口。 / The lower-level API.
    pub fn api(&self) -> Api {
        self.core.api
    }
    /// 旧的登记入口。用编号登记的回调在这种写法里没人接，自定义通道这类不带回调的才用它。
    /// The lower-level registration. Nothing here receives callbacks registered by number, so use
    /// it for what has none, such as plugin channels.
    pub fn registrar(&self) -> &Registrar {
        &self.core.registrar
    }

    /// 把声明过的东西交给宿主。 / Hands everything declared to the host.
    fn finish(self, plugin: P) -> Result<Loaded<P>> {
        let (plugin, core) = (Arc::new(plugin), self.core);
        core.seat_plugin(&plugin);
        let mut keep: Vec<Record> = Vec::new();
        let mut failed = Vec::new();
        let mut note = |what: String, result: Result<(), Error>| {
            if let Err(error) = result {
                failed.push(format!("{what}: {error}"));
            }
        };
        for listen in self.listeners {
            let done = listen.register(core).map_err(Error::from);
            note(format!("监听 / listening to {}", listen.name), done);
            keep.push(listen.bound);
        }
        let own = |kind: u16, priority: u8, call: abi::ListenerFn| {
            let listen = core.host().listen.ok_or(Status::TOO_OLD)?;
            let user = std::ptr::from_ref(core) as u64;
            check(unsafe { listen(kind, priority, 0, Some(call), user) })
        };
        if !core
            .forget
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty()
        {
            // 排在插件自己的后面，离服时还读得到。 / After the plugin's own, which can still read them.
            let done = own(abi::PLAYER_QUIT, abi::MONITOR, left).map_err(Error::from);
            note("PlayerQuit".into(), done);
        }
        if core.host().open_window.is_some() {
            let done = own(abi::WINDOW_CLICK, abi::NORMAL, menu::clicked)
                .and_then(|()| own(abi::WINDOW_CLOSE, abi::NORMAL, menu::closed));
            note("WindowClick".into(), done.map_err(Error::from));
        }
        for (node, level) in self.nodes {
            let done = core.registrar.permission_node(&node, level);
            note(
                format!("权限 / permission {node}"),
                done.map_err(Error::from),
            );
        }
        if self.provider.is_some() {
            let done = core.registrar.permission_provider(0);
            note("permission_provider".into(), done.map_err(Error::from));
        }
        for command in self.commands {
            let name = command.name().to_owned();
            let done = command.register(core).map(|records| keep.extend(records));
            note(format!("命令 / command /{name}"), done);
        }
        for (slot, merge) in self.merges {
            let user = Arc::as_ptr(&merge) as u64;
            let register = core.host().on_islands_merged.ok_or(Status::TOO_OLD);
            match register.and_then(|f| check(unsafe { f(slot, Some(joined), user) })) {
                Err(Status::TOO_OLD | Status::UNAVAILABLE) => {
                    let line = "服务端还不会合并岛的数据，并岛时留下接收那座岛的 / the server cannot combine island values yet and keeps the receiving island's";
                    core.log.log(abi::LOG_WARN, line);
                }
                done => note("island_state_merged".into(), done.map_err(Error::from)),
            }
            keep.push(merge);
        }
        if !failed.is_empty() {
            // 有的已经登记上了，宿主还拿着它们的地址。 / The host holds the addresses of some already.
            std::mem::forget(keep);
            return Err(Error::new(failed.join("; ")));
        }
        Ok(Loaded {
            plugin,
            provider: self.provider,
            _keep: keep,
            core,
        })
    }
}
unsafe extern "C" fn left(event: *mut abi::EventHeader, user: u64) -> Status {
    let core = unsafe { &*(user as *const Core) };
    let player = unsafe { (*event.cast::<abi::PlayerQuit>()).player };
    static QUIET: AtomicU32 = AtomicU32::new(0);
    let clear = || {
        let all = core.forget.lock().unwrap_or_else(PoisonError::into_inner);
        all.iter().for_each(|forget| forget(player));
        Ok(())
    };
    guard(core, "player_map", &QUIET, clear, || 0)
}

/// 装好的插件。字段顺序就是释放顺序。 / A loaded plugin; its fields drop in this order.
struct Loaded<P> {
    plugin: Arc<P>,
    provider: Option<Provider<P>>,
    _keep: Vec<Record>,
    core: &'static Core,
}

/// 把高层写法接到旧的插件入口上，[`plugin!`](crate::plugin) 用它。
/// Fits this style onto the lower-level entry, for [`plugin!`](crate::plugin).
#[doc(hidden)]
pub struct Kit<P: Plugin> {
    loaded: ManuallyDrop<Loaded<P>>,
    /// 走过 `on_disable`。只有这时宿主才保证不再有回调；启用失败的那种还可能有后台任务在跑，所以不释放。
    /// `on_disable` ran. Only then does the host promise no more callbacks; after a failed enable
    /// background work may still run, so nothing is freed.
    closed: AtomicBool,
}
impl<P: Plugin> Kit<P> {
    fn lifecycle(&self, name: &str, f: impl FnOnce(&P, Server<'_>) -> Result) -> Status {
        let (core, mut failed) = (self.loaded.core, false);
        let run = || {
            let done = f(&self.loaded.plugin, Server::new(core));
            done.inspect_err(|_| failed = true)
        };
        match guard(core, name, &AtomicU32::new(0), run, || 0) {
            // `say` 在这里也算没做成。 / A spoken line still means failure here.
            Status::OK if failed => Status::REFUSED,
            status => status,
        }
    }
    fn saves(&self, f: impl Fn(Arc<dyn super::saved::Flush>)) {
        let saves = &self.loaded.core.saves;
        let all = saves.lock().unwrap_or_else(PoisonError::into_inner).clone();
        all.into_iter().for_each(f);
    }
    fn flush(&self) {
        self.saves(|save| {
            guard(
                self.loaded.core,
                "Saved",
                &AtomicU32::new(0),
                || save.flush(),
                || 0,
            );
        });
    }
}
impl<P: Plugin> crate::Plugin for Kit<P> {
    fn on_load(registrar: &Registrar) -> Result<Self, Status> {
        let core = Core::new(registrar.clone());
        let mut app = App {
            core,
            listeners: Vec::new(),
            commands: Vec::new(),
            nodes: Vec::new(),
            provider: None,
            merges: Vec::new(),
            states: 0,
        };
        let loaded = P::load(&mut app).and_then(|plugin| app.finish(plugin));
        let loaded = loaded.map_err(|error| {
            core.log.log(abi::LOG_ERROR, &format!("{error:?}"));
            Status::INVALID
        })?;
        Ok(Self {
            loaded: ManuallyDrop::new(loaded),
            closed: AtomicBool::new(false),
        })
    }
    fn on_enable(&self) -> Status {
        let status = self.lifecycle("enable", |plugin, server| {
            let openings = &self.loaded.core.openings;
            let all = std::mem::take(&mut *openings.lock().unwrap_or_else(PoisonError::into_inner));
            all.into_iter().try_for_each(|open| open(server.api()))?;
            plugin.enable(server)
        });
        match status {
            // `load` 里改过的那时排不了写盘。 / Changes made in `load` could not plan a write then.
            Status::OK => self.saves(|save| save.kick()),
            _ => self.flush(),
        }
        status
    }
    fn on_disable(&self) -> Status {
        let status = self.lifecycle("disable", P::disable);
        self.flush();
        self.closed.store(true, Ordering::Release);
        status
    }
    fn save_dev_state(&self) -> Vec<u8> {
        self.loaded.plugin.save_dev_state()
    }
    fn restore_dev_state(&mut self, state: &[u8]) {
        match Arc::get_mut(&mut self.loaded.plugin) {
            Some(plugin) => plugin.restore_dev_state(state),
            None => {
                let line = "load 里已经开始了流程，开发重启的状态交不过去 / a flow already began in `load`, so the dev state cannot be handed over";
                self.loaded.core.log.log(abi::LOG_WARN, line);
            }
        }
    }
    fn on_permission_query(
        &self,
        player: PermissionPlayer<'_>,
        node: &str,
        _: u64,
    ) -> Result<Option<bool>, Status> {
        let provider = self.loaded.provider.as_ref();
        Ok(provider.and_then(|answer| answer(&self.loaded.plugin, player, node)))
    }
}
impl<P: Plugin> Drop for Kit<P> {
    fn drop(&mut self) {
        if !*self.closed.get_mut() {
            return;
        }
        let core = self.loaded.core;
        core.jobs.clear();
        core.alarms.clear();
        core.flows.clear();
        core.screens.drain();
        core.forget
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        core.saves
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        unsafe { ManuallyDrop::drop(&mut self.loaded) };
    }
}

/// 用编号登记的旧回调在这种写法里没人接，说清楚而不是悄悄吞掉。
/// Nothing here receives callbacks registered by number, and this says so instead of swallowing
/// them.
fn unanswered() -> Status {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        eprintln!("bamboo-plugin: 用 `plugin!` 导出的插件收不到按编号登记的回调，换成闭包，或改用 `export_plugin!` / a plugin exported with `plugin!` receives no callbacks registered by number; pass closures, or use `export_plugin!`");
    });
    Status::UNAVAILABLE
}
macro_rules! unanswered {
    ($($name:ident($($ty:ty),*);)*) => {$(
        unsafe extern "C" fn $name($(_: $ty),*) -> Status { unanswered() }
    )*};
}
unanswered! {
    event(*mut abi::EventHeader, u64);
    command(abi::Handle, abi::Str, u64);
    parsed(abi::Handle, abi::CommandArguments, u64);
    suggestion(*const abi::SuggestionRequest, abi::SuggestionAddFn, *mut u8, u64);
    task(abi::Handle, u64);
    chunk(*const abi::ChunkView, u64);
    merge(u64, abi::Str, abi::Str, *mut abi::TextBuffer, u64);
    service(abi::Str, abi::Str, abi::ServiceAnswerFn, *mut u8, u64);
}
#[doc(hidden)]
pub fn entries(permission: abi::PermissionProviderFn) -> Entries {
    Entries {
        event,
        monitor: event,
        command,
        task,
        parsed_command: parsed,
        suggestion,
        retired: task,
        permission,
        chunk,
        merge,
        service,
    }
}

/// 导出插件，一个库里写一次：`plugin!(Hello);`。
///
/// - `plugin!(Hello, min_abi = 3)` 也装得进只有 1.3 的服务端，那里没有的函数返回 `TOO_OLD`；
/// - `plugin!(Hello, static_when = test)` 在测试里不占导出名，几个插件能一起编进测试。
///
/// Exports the plugin, once per library: `plugin!(Hello);`.
///
/// - `plugin!(Hello, min_abi = 3)` also loads on 1.3 servers, where missing functions return
///   `TOO_OLD`;
/// - `plugin!(Hello, static_when = test)` leaves the export name free in tests, so that several
///   plugins can be built into one.
#[macro_export]
macro_rules! plugin {
    ($plugin:ty $(,)?) => {
        $crate::plugin!($plugin, min_abi = $crate::abi::ABI_MINOR);
    };
    ($plugin:ty, static_when = $condition:meta $(,)?) => {
        $crate::plugin!($plugin, min_abi = $crate::abi::ABI_MINOR, static_when = $condition);
    };
    ($plugin:ty, min_abi = $minor:expr $(,)?) => {
        $crate::plugin!(@entry #[unsafe(no_mangle)] $plugin, $minor);
    };
    ($plugin:ty, min_abi = $minor:expr, static_when = $condition:meta $(,)?) => {
        $crate::plugin!(@entry #[cfg_attr(not($condition), unsafe(no_mangle))] $plugin, $minor);
    };
    (@entry #[$export:meta] $plugin:ty, $minor:expr) => {
        #[cfg(panic = "abort")]
        compile_error!("native plugins require panic = \"unwind\"");

        /// 返回本插件的静态描述符。 / Return this plugin's static descriptor.
        #[$export]
        pub extern "C" fn bamboo_plugin_v1() -> *const $crate::abi::PluginDescriptor {
            use $crate::abi;
            static INSTANCE: $crate::Instance<$crate::kit::Kit<$plugin>> = $crate::Instance::empty();
            unsafe extern "C" fn load(
                host: *const abi::HostTable,
                info: *const abi::LoadInfo,
            ) -> abi::Status {
                unsafe { INSTANCE.load(host, info, $crate::kit::entries(permission)) }
            }
            unsafe extern "C" fn permission(
                subject: *const abi::PermissionSubject,
                key: abi::Str,
                user: u64,
                out: *mut u8,
            ) -> abi::Status {
                unsafe { INSTANCE.permission(subject, key, user, out) }
            }
            extern "C" fn enable() -> abi::Status {
                INSTANCE.enable()
            }
            extern "C" fn disable() -> abi::Status {
                INSTANCE.disable()
            }
            static DESCRIPTOR: abi::PluginDescriptor = abi::PluginDescriptor {
                size: std::mem::size_of::<abi::PluginDescriptor>() as u32,
                abi_major: abi::ABI_MAJOR,
                abi_minor: {
                    const MINOR: u16 = $minor;
                    assert!(
                        MINOR <= abi::ABI_MINOR,
                        "min_abi is newer than the bamboo-plugin crate this plugin is built with"
                    );
                    MINOR
                },
                on_load: Some(load),
                on_enable: Some(enable),
                on_disable: Some(disable),
            };
            &DESCRIPTOR
        }
    };
}
