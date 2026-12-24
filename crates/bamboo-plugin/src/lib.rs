//! 原生插件的登记与生命周期。/ Native plugin registration and lifecycle.
//! 只有骑乘 46、生物状态 163、164、166–169 和施法 176 的监听让持岛线程按实体线程数 0 执行整个实体阶段，各岛仍可并行；此时即使监听器只读，世界随机序列、随后方块随机刻和实体存档值也跟随精确驱动。其余实体事件保留配置的实体并行度，在原检查点或命令落地处同步询问持岛线程，空监听与无插件结果一致。
//! Only rides 46, mob state events 163, 164 and 166–169 and spell casts 176 select precise island-thread entity ticks, including their world random stream; islands can still run concurrently. Other entity events keep the configured entity parallelism and ask the island thread at the original check or where commands land, so an empty listener matches no plugin.
mod blocks;
mod boss_bar;
mod combat;
mod context;
mod currency;
mod dev_state;
mod entities;
mod extensions;
mod instance;
pub mod kit;
pub use kit::prelude;
mod ledger;
mod nbt;
mod players;
mod regions;
mod server;
#[cfg(feature = "config")]
pub mod settings;
mod stacks;
pub use dev_state::{DEV_STATE_DIR, DEV_STATE_MARKER};
mod island_local;
mod persistent;
mod world_events;
pub use abi::DataTarget;
pub use abi::Status;
pub use world_events::Positions;
mod command;
pub use blocks::{ChunkCopy, MapRect};
pub use boss_bar::{BossBar, BossBarEdit};
pub use command::{
    ArgumentKind, Arguments, CommandNode, CommandScope, SuggestionRequest, Suggestions,
};
pub use context::{Api, Blocks, BookPages, Entries, Event, EventData, ServerList, StatusPlayer};
pub use currency::{AmountError, Currency, PayError, Payment, format_amount, parse_amount};
#[doc(hidden)]
pub use instance::Instance;
pub use island_local::IslandLocal;
pub use mc_bamboo_plugin_abi as abi;
pub use persistent::{Compound, ItemCopy, PersistentKey, PersistentValue, SlotEdit, Tag};
pub use players::{ResourcePack, TitleTimes};
pub use server::{NameTag, Remote};
pub use stacks::{Slot, Trade, Window};
use std::{
    cell::Cell,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::Once,
};

/// 当前回调的日志出口，可以由插件保存。 / Log sink scoped by the host to the active callback.
#[derive(Clone, Copy)]
pub struct Logger(abi::LogFn);

impl Logger {
    /// 把文本转给宿主。 / Forward text to the host.
    pub fn log(self, level: u8, message: &str) -> Status {
        unsafe { (self.0)(level, abi::Str::borrowed(message)) }
    }
}

/// 本次权限查询的玩家资料。 / Player facts for a permission query.
pub struct PermissionPlayer<'a> {
    /// 在线连接句柄。 / Online player handle.
    pub player: abi::Handle,
    /// 持久 UUID。 / Persistent UUID.
    pub uuid: abi::Uuid,
    /// 玩家名。 / Player name.
    pub name: &'a str,
    /// OP 等级。 / OP level.
    pub level: u8,
    /// 所在的维度。 / Current dimension.
    pub dimension: abi::Handle,
}

/// 插件自己的状态必须能由多个岛同时访问。 / State must support concurrent island callbacks.
pub trait Plugin: Send + Sync + Sized + 'static {
    /// 权限提供者回答一次玩家节点检查。只会问插件登记的节点；原版命令和选择器
    /// （`minecraft.command.…`）要由 [`Self::on_permission_query`] 来管，否则照原来的等级。
    /// Answer one named permission query as the provider. Only nodes of plugins are asked here;
    /// vanilla commands and selectors (`minecraft.command.…`) keep their levels unless
    /// [`Self::on_permission_query`] takes them.
    fn on_permission(&self, _: PermissionPlayer<'_>, _: &str, _: u64) -> Result<bool, Status> {
        Ok(false)
    }
    /// 同 [`Self::on_permission`]，能答 `None` 表示没有意见，按登记的缺省等级算，没登记过的节点就是
    /// 不允许。原版命令的 `minecraft.command.<根>` 和选择器的 `minecraft.command.selector` 也问它。
    /// 写了它就不用再写上面那个。返回错误也按缺省等级算，要拒绝就答 `Some(false)`。
    ///
    /// As [`Self::on_permission`], but `None` abstains and leaves it to the registered default level,
    /// which denies nodes nobody registered. Vanilla commands (`minecraft.command.<root>`) and
    /// selectors (`minecraft.command.selector`) are asked here too. Implement this one instead of the above, not both. An
    /// error also falls back to the default level, so answer `Some(false)` to deny.
    fn on_permission_query(
        &self,
        player: PermissionPlayer<'_>,
        node: &str,
        user: u64,
    ) -> Result<Option<bool>, Status> {
        if node.starts_with("minecraft.command.") {
            return Ok(None);
        }
        self.on_permission(player, node, user).map(Some)
    }

    /// 读取配置并登记监听器。 / Read configuration and register listeners.
    fn on_load(registrar: &Registrar) -> Result<Self, Status>;
    /// 世界就绪，第一刻尚未开始。 / The world is ready, before the first tick.
    fn on_enable(&self) -> Status {
        Status::OK
    }
    /// 正常关服的最后一次存盘之前。在线的人这之前已经各收到一次离服。
    /// Before the final save on normal shutdown, after everyone online was reported leaving.
    fn on_disable(&self) -> Status {
        Status::OK
    }
    /// 开发重启时在 `on_disable` 之后调用，返回要带到重启后的字节；返回空表示不带。
    /// 普通关服不调用。只限开发用，格式由插件自己定。
    /// Called after `on_disable` during a dev restart only; the bytes are handed back after
    /// the restart. Empty means nothing to carry. For development only; the format is yours.
    fn save_dev_state(&self) -> Vec<u8> {
        Vec::new()
    }
    /// 开发重启后，`on_load` 成功之后交回上一次 `save_dev_state` 的字节。代码改过，旧格式
    /// 可能对不上，读不懂时忽略即可。
    /// After a dev restart, hands back the last `save_dev_state` bytes once `on_load`
    /// succeeded. The code may have changed, so ignore bytes you cannot read.
    fn restore_dev_state(&mut self, _state: &[u8]) {}
    /// 普通事件回调 / Mutable listener.
    fn on_event(&self, _: &mut Event<'_>, _: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 观察监听器 / Read-only monitor.
    fn on_monitor(&self, _: &Event<'_>, _: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 根命令及其贪婪参数 / Command root and its greedy argument.
    fn on_command(&self, _: abi::Handle, _: &str, _: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 执行已解析命令。 / Execute a parsed command.
    fn on_parsed_command(&self, _: abi::Handle, _: Arguments<'_>, _: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 在专用线程上从快照产生补全。 / Produce suggestions from a snapshot on a dedicated worker.
    fn on_suggestion(
        &self,
        _: SuggestionRequest<'_>,
        _: &mut Suggestions<'_>,
        _: u64,
    ) -> Result<(), Status> {
        Ok(())
    }
    /// 到期任务；按玩家调度时传到期时的玩家 / Due task and resolved player handle.
    fn on_task(&self, _: abi::Handle, _: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 目标消失 / Target retired.
    fn on_retired(&self, _: u64) -> Result<(), Status> {
        Ok(())
    }
    /// [`Api::read_chunk`] 读到的一块，`None` 是没有这一块。在后台线程上，不能碰世界。
    /// A chunk from [`Api::read_chunk`], `None` when there is none. Runs on a background thread
    /// without world access.
    fn on_chunk(&self, _: Option<ChunkCopy<'_>>, _: u64) -> Result<(), Status> {
        Ok(())
    }
    /// 两座岛合并，把一个槽两边的值并成一个；`kept` 是接收岛的，缺省留它。要先
    /// [`Registrar::on_islands_merged`]。同样的两个值要得出同样的结果，宿主可能多问一次。
    ///
    /// Two islands merge: combine both values of a slot. `kept` is the receiving island's and the
    /// default. Register with [`Registrar::on_islands_merged`]. Equal inputs must give equal answers;
    /// the host may ask twice.
    fn on_islands_merged(&self, _: u64, kept: &str, _: &str, _: u64) -> Result<String, Status> {
        Ok(kept.to_owned())
    }
    /// 别的插件用 [`Api::call_service`] 直接调过来，返回回信。参数是调用方的插件 ID、请求和
    /// [`Api::provide_call`] 时给的数。
    ///
    /// 在对方的线程上、借着对方的岛，好几座岛会同时进来；对方在后台任务里调的话，世界碰不到。
    /// 「不行」是正常的回答，写进回信；返回错误表示这次没做成，会记进日志，对方收到同一个错误。
    ///
    /// Another plugin called through [`Api::call_service`]; return the answer. The arguments are the
    /// caller's plugin ID, the request and the number given to [`Api::provide_call`].
    ///
    /// Runs on the caller's thread with the caller's island, possibly from several islands at once;
    /// a caller in a background task has no world to lend. A plain "no" belongs in the answer. An
    /// error means the call failed: it is logged and the caller receives the same error.
    fn on_service_call(&self, _: &str, _: &str, _: u64) -> Result<String, Status> {
        Err(Status::UNAVAILABLE)
    }
}

/// 监听器入口；user 是登记时指定的值。 / Listener receiving its registration cookie.
pub trait Listener {
    /// 在事件所属线程执行。 / Run on the thread owning the event.
    fn on_event(header: &mut abi::EventHeader, user: u64) -> Status;
}

/// 只在装载回调中登记，目录由本对象拥有。 / Load-time registrar with an owned directory.
#[derive(Clone)]
pub struct Registrar {
    dir: PathBuf,
    log: Logger,
    listen: abi::ListenFn,
    api: Api,
}

impl Registrar {
    unsafe fn read(
        host: *const abi::HostTable,
        info: *const abi::LoadInfo,
        entries: Entries,
    ) -> Result<Self, Status> {
        if host.is_null() || info.is_null() {
            return Err(Status::INVALID);
        }
        // 先读共同前缀里的尺寸。宿主的表比自己短时只拷它有的部分，缺的函数留空，调到返回
        // TOO_OLD；版本够不够由宿主按描述符里声明的小版本判断。
        // Read the sizes in the common prefix first. When the host's table is shorter, copy
        // what it has; calling a missing function returns TOO_OLD. The host checks the minor
        // version declared in the descriptor.
        const LOADABLE: usize = std::mem::offset_of!(abi::HostTable, command);
        let size = unsafe { host.cast::<u32>().read() } as usize;
        if size < LOADABLE
            || unsafe { info.cast::<u32>().read() } < size_of::<abi::LoadInfo>() as u32
        {
            return Err(Status::TOO_OLD);
        }
        let mut table = abi::HostTable::default();
        unsafe {
            std::ptr::copy_nonoverlapping(
                host.cast::<u8>(),
                (&raw mut table).cast::<u8>(),
                size.min(size_of::<abi::HostTable>()),
            );
        }
        // 每次装载留下一份，不到 2 KB；库本来就到进程结束才走。
        // One copy per load stays behind, under 2 KB; the library is resident anyway.
        let host: &'static abi::HostTable = Box::leak(Box::new(table));
        let path = unsafe { (*info).plugin_dir.as_str() }.ok_or(Status::INVALID)?;
        let dir = PathBuf::from(path);
        if !dir.is_absolute() {
            return Err(Status::INVALID);
        }
        Ok(Self {
            dir,
            api: Api(host, Box::leak(Box::new(entries))),
            log: Logger(host.log.ok_or(Status::INVALID)?),
            listen: host.listen.ok_or(Status::INVALID)?,
        })
    }

    /// 插件根目录的绝对路径。 / Absolute plugin root.
    pub fn plugin_dir(&self) -> &Path {
        &self.dir
    }

    /// 本插件的日志出口。 / Logger for this plugin.
    pub fn logger(&self) -> Logger {
        self.log
    }

    /// 可保存到插件状态 / Access functions safe to keep in the plugin.
    pub fn api(&self) -> Api {
        self.api
    }
    /// 声明本插件收发的通道，入站监听登记 PLUGIN_MESSAGE。 / Declare a channel for sending and receiving.
    pub fn channel(&self, name: &str) -> Result<(), Status> {
        let register = self.api.0.register_channel.ok_or(Status::TOO_OLD)?;
        context::result(unsafe { register(abi::Str::borrowed(name)) })
    }
    /// 登记普通监听器 / Register a mutable listener.
    pub fn event(
        &self,
        kind: u16,
        priority: u8,
        ignore_cancelled: bool,
        user: u64,
    ) -> Result<(), Status> {
        if priority >= abi::MONITOR {
            return Err(Status::INVALID);
        }
        let s = unsafe {
            (self.listen)(
                kind,
                priority,
                u8::from(ignore_cancelled),
                Some(self.api.1.event),
                user,
            )
        };
        if s == Status::OK { Ok(()) } else { Err(s) }
    }
    /// 登记只读观察者 / Register a read-only monitor.
    pub fn monitor(&self, kind: u16, ignore_cancelled: bool, user: u64) -> Result<(), Status> {
        let s = unsafe {
            (self.listen)(
                kind,
                abi::MONITOR,
                u8::from(ignore_cancelled),
                Some(self.api.1.monitor),
                user,
            )
        };
        if s == Status::OK { Ok(()) } else { Err(s) }
    }
    /// 登记可带一段原文参数的根命令 / Register a command with an optional raw argument.
    pub fn command(&self, name: &str, level: u8, user: u64) -> Result<(), Status> {
        let f = self.api.0.command.ok_or(Status::TOO_OLD)?;
        let s = unsafe {
            f(
                abi::Str::borrowed(name),
                level,
                Some(self.api.1.command),
                user,
            )
        };
        if s == Status::OK { Ok(()) } else { Err(s) }
    }

    /// 登记命名节点的缺省最低 OP 等级。 / Register a named node's default minimum OP level.
    pub fn permission_node(&self, node: &str, level: u8) -> Result<(), Status> {
        let f = self.api.0.permission_node.ok_or(Status::TOO_OLD)?;
        context::result(unsafe { f(abi::Str::borrowed(node), level) })
    }

    /// 申请接管权限查询。较早的提供者已登记时返回 REFUSED。 / Become the provider, or get REFUSED if one was already registered.
    pub fn permission_provider(&self, user: u64) -> Result<(), Status> {
        let f = self.api.0.permission_provider.ok_or(Status::TOO_OLD)?;
        context::result(unsafe { f(Some(self.api.1.permission), user) })
    }

    /// 按节点下标指定权限名，None 沿用该节点的 OP 等级。 / Assign named permissions by node index, with None using the OP level.
    pub fn command_tree_with_permissions(
        &self,
        scope: CommandScope,
        nodes: &[CommandNode<'_>],
        permissions: &[Option<&str>],
    ) -> Result<(), Status> {
        if nodes.len() != permissions.len() {
            return Err(Status::INVALID);
        }
        let f = self.api.0.permission_tree.ok_or(Status::TOO_OLD)?;
        let nodes: Vec<_> = nodes.iter().map(|n| n.to_abi(*self.api.1)).collect();
        let permissions: Vec<_> = permissions
            .iter()
            .map(|key| abi::Str::borrowed(key.unwrap_or("")))
            .collect();
        context::result(unsafe {
            f(
                scope as u8,
                nodes.as_ptr(),
                permissions.as_ptr(),
                nodes.len(),
            )
        })
    }

    /// 登记父节点在前的一棵命令树。 / Register one parent-first command tree.
    pub fn command_tree(
        &self,
        scope: CommandScope,
        nodes: &[CommandNode<'_>],
    ) -> Result<(), Status> {
        let call = self.api.0.command_tree.ok_or(Status::TOO_OLD)?;
        let nodes: Vec<_> = nodes.iter().map(|n| n.to_abi(*self.api.1)).collect();
        let status = unsafe { call(scope as u8, nodes.as_ptr(), nodes.len()) };
        if status == Status::OK {
            Ok(())
        } else {
            Err(status)
        }
    }

    /// 按种类和优先级登记监听器。 / Register a listener for a kind and priority.
    pub fn listen<L: Listener>(&self, kind: u16, priority: u8, flags: u8, user: u64) -> Status {
        if priority == abi::MONITOR {
            return Status::INVALID;
        }
        unsafe extern "C" fn call<L: Listener>(event: *mut abi::EventHeader, user: u64) -> Status {
            guarded(None, || match unsafe { event.as_mut() } {
                Some(header) => L::on_event(header, user),
                None => Status::INVALID,
            })
        }
        unsafe { (self.listen)(kind, priority, flags, Some(call::<L>), user) }
    }
}

thread_local! { static PANICKED_AT: Cell<Option<String>> = const { Cell::new(None) }; }

/// 记下 panic 在哪一行，好写进服务端日志：缺省只打到标准错误，日志文件里看不到。
/// Remember where a panic happened for the server log; by default it only reaches stderr.
fn watch_panics() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // 线程正在退出时没有地方可存。 / Nowhere to keep it while the thread exits.
            let _ = PANICKED_AT.try_with(|at| at.set(info.location().map(ToString::to_string)));
            previous(info);
        }));
    });
}

fn guarded(log: Option<Logger>, f: impl FnOnce() -> Status) -> Status {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(status) => status,
        Err(payload) => {
            if let Some(logger) = log {
                let text = payload
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| payload.downcast_ref::<&str>().copied())
                    .unwrap_or("plugin panicked");
                match PANICKED_AT.take() {
                    Some(at) => logger.log(abi::LOG_ERROR, &format!("panicked at {at}: {text}")),
                    None => logger.log(abi::LOG_ERROR, text),
                };
            }
            // panic_any 的载荷也可能在析构时 panic。 / A panic payload can itself panic on drop.
            if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
                std::mem::forget(second);
            }
            Status::PANICKED
        }
    }
}

/// 导出动态入口；静态测试可直接调用同一个 bamboo_plugin_v1。
/// 多个静态插件链接进同一测试时，用 static_when 指定取消符号导出的条件。
/// Export the library entry point, also callable directly from static tests. Use
/// `static_when = feature = "static-registration"` to link multiple plugins into one test.
///
/// 缺省只能装在不比本 SDK 旧的宿主上。写 `min_abi = 2` 就能装到 1.2 的宿主，用更新的函数之前
/// 先问 [`Api::supports`]。
///
/// By default the plugin loads only on hosts at least as new as this SDK. `min_abi = 2` accepts
/// 1.2 hosts; ask [`Api::supports`] before using anything newer.
///
/// ```
/// # use bamboo_plugin::{Plugin, Registrar, Status};
/// # struct Mine;
/// # impl Plugin for Mine {
/// #     fn on_load(_: &Registrar) -> Result<Self, Status> { Ok(Self) }
/// # }
/// bamboo_plugin::export_plugin!(Mine, min_abi = 2);
/// # assert_eq!(unsafe { (*bamboo_plugin_v1()).abi_minor }, 2);
/// ```
#[macro_export]
macro_rules! export_plugin {
    ($plugin:ty $(,)?) => {
        $crate::export_plugin!($plugin, min_abi = $crate::abi::ABI_MINOR);
    };
    ($plugin:ty, static_when = $condition:meta $(,)?) => {
        $crate::export_plugin!($plugin, min_abi = $crate::abi::ABI_MINOR, static_when = $condition);
    };
    ($plugin:ty, min_abi = $minor:expr $(,)?) => {
        $crate::export_plugin!(@entry #[unsafe(no_mangle)] $plugin, $minor);
    };
    ($plugin:ty, min_abi = $minor:expr, static_when = $condition:meta $(,)?) => {
        $crate::export_plugin!(@entry #[cfg_attr(not($condition), unsafe(no_mangle))] $plugin, $minor);
    };
    (@entry #[$export:meta] $plugin:ty, $minor:expr) => {
        #[cfg(panic = "abort")]
        compile_error!("native plugins require panic = \"unwind\"");

        /// 返回本插件的静态描述符。 / Return this plugin's static descriptor.
        #[$export]
        pub extern "C" fn bamboo_plugin_v1() -> *const $crate::abi::PluginDescriptor {
            use $crate::abi;
            static INSTANCE: $crate::Instance<$plugin> = $crate::Instance::empty();
            unsafe extern "C" fn load(
                host: *const abi::HostTable,
                info: *const abi::LoadInfo,
            ) -> abi::Status {
                unsafe { INSTANCE.load(host, info,$crate::Entries{event,monitor,command,task,retired,parsed_command,suggestion,permission,chunk,merge,service}) }
            }
            unsafe extern "C" fn event(p:*mut abi::EventHeader,user:u64)->abi::Status{unsafe{INSTANCE.event(p,user,false)}}
            unsafe extern "C" fn monitor(p:*mut abi::EventHeader,user:u64)->abi::Status{unsafe{INSTANCE.event(p,user,true)}}
            unsafe extern "C" fn command(p:abi::Handle,s:abi::Str,user:u64)->abi::Status{
                INSTANCE.callback(|plugin| <$plugin as $crate::Plugin>::on_command(plugin,p,unsafe{s.as_str()}.ok_or(abi::Status::INVALID)?,user))
            }
            unsafe extern "C" fn parsed_command(p:abi::Handle,args:abi::CommandArguments,user:u64)->abi::Status{
                INSTANCE.callback(|plugin| <$plugin as $crate::Plugin>::on_parsed_command(plugin,p,unsafe{$crate::Arguments::from_abi(args)}?,user))
            }
            unsafe extern "C" fn suggestion(r:*const abi::SuggestionRequest,add:abi::SuggestionAddFn,output:*mut u8,user:u64)->abi::Status{
                INSTANCE.callback(|plugin| {
                    let request=unsafe{$crate::SuggestionRequest::from_abi(r.as_ref().ok_or(abi::Status::INVALID)?)}?;
                    let mut out=unsafe{$crate::Suggestions::from_abi(add,output)};
                    <$plugin as $crate::Plugin>::on_suggestion(plugin,request,&mut out,user)
                })
            }
            unsafe extern "C" fn permission(subject: *const abi::PermissionSubject, key: abi::Str, user: u64, out: *mut u8) -> abi::Status {
                unsafe { INSTANCE.permission(subject, key, user, out) }
            }
            unsafe extern "C" fn chunk(view: *const abi::ChunkView, user: u64) -> abi::Status {
                unsafe { INSTANCE.chunk(view, user) }
            }
            unsafe extern "C" fn merge(slot: u64, kept: abi::Str, dropped: abi::Str, out: *mut abi::TextBuffer, user: u64) -> abi::Status {
                unsafe { INSTANCE.merge(slot, kept, dropped, out, user) }
            }
            unsafe extern "C" fn service(caller: abi::Str, request: abi::Str, answer: abi::ServiceAnswerFn, output: *mut u8, user: u64) -> abi::Status {
                unsafe { INSTANCE.service(caller, request, answer, output, user) }
            }
            extern "C" fn task(p:abi::Handle,user:u64)->abi::Status{INSTANCE.callback(|plugin|<$plugin as $crate::Plugin>::on_task(plugin,p,user))}
            extern "C" fn retired(_:abi::Handle,user:u64)->abi::Status{
                INSTANCE.callback(|plugin|<$plugin as $crate::Plugin>::on_retired(plugin,user))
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

#[cfg(test)]
mod calls_tests;
#[cfg(test)]
mod tests {
    use super::*;

    struct Closing;
    impl Plugin for Closing {
        fn on_load(_: &Registrar) -> Result<Self, Status> {
            Ok(Self)
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            panic!("closing")
        }
    }
    impl Drop for Closing {
        fn drop(&mut self) {
            panic!("dropping")
        }
    }
    mod first {
        export_plugin!(super::Closing, static_when = test);
    }
    mod second {
        export_plugin!(super::Closing, static_when = test);
    }

    static OLD_HOST: std::sync::Mutex<Option<Api>> = std::sync::Mutex::new(None);
    struct Careful;
    impl Plugin for Careful {
        fn on_load(registrar: &Registrar) -> Result<Self, Status> {
            *OLD_HOST.lock().unwrap() = Some(registrar.api());
            Ok(Self)
        }
    }
    mod careful {
        export_plugin!(super::Careful, min_abi = 2, static_when = test);
    }

    /// 1.2 的宿主只给到 `set_event_items`，后面的函数缺着也不会读出界。
    /// A 1.2 host stops at `set_event_items`; the functions after it are missing, not garbage.
    #[test]
    fn a_plugin_that_accepts_an_older_host_can_ask_what_it_has() {
        extern "C" fn log(_: u8, _: abi::Str) -> Status {
            Status::OK
        }
        extern "C" fn listen(_: u16, _: u8, _: u8, _: Option<abi::ListenerFn>, _: u64) -> Status {
            Status::OK
        }
        #[repr(C)]
        struct Older(
            [usize; std::mem::offset_of!(abi::HostTable, owns_chunk) / size_of::<usize>()],
        );
        let host = abi::HostTable {
            size: size_of::<Older>() as u32,
            abi_minor: 2,
            log: Some(log),
            listen: Some(listen),
            ..Default::default()
        };
        // 真的只有这么长，读多了会被内存检查抓到。 / Truly this short, so an overread is caught.
        let host = Box::new(unsafe { (&raw const host).cast::<Older>().read() });
        let dir = std::env::current_dir().unwrap();
        let info = abi::LoadInfo {
            size: size_of::<abi::LoadInfo>() as u32,
            plugin_dir: abi::Str::borrowed(dir.to_str().unwrap()),
        };
        let descriptor = unsafe { &*careful::bamboo_plugin_v1() };
        assert_eq!((descriptor.abi_major, descriptor.abi_minor), (1, 2));
        let load = descriptor.on_load.unwrap();
        assert_eq!(
            unsafe { load((&raw const *host).cast(), &info) },
            Status::OK
        );
        let api = OLD_HOST.lock().unwrap().take().unwrap();
        assert_eq!(
            [1, 2, 3].map(|minor| api.supports(minor)),
            [true, true, false]
        );
        assert_eq!(api.show_dialog(1, "{}"), Err(Status::TOO_OLD));
        assert_eq!(
            api.read_blocks(Default::default(), &mut Blocks::default()),
            Err(Status::TOO_OLD)
        );
    }

    #[test]
    fn static_entries_isolate_disable_and_destructor_panics() {
        extern "C" fn log(_: u8, _: abi::Str) -> Status {
            Status::OK
        }
        extern "C" fn listen(_: u16, _: u8, _: u8, _: Option<abi::ListenerFn>, _: u64) -> Status {
            Status::OK
        }
        let host = abi::HostTable {
            size: size_of::<abi::HostTable>() as u32,
            abi_minor: abi::ABI_MINOR,
            log: Some(log),
            listen: Some(listen),
            ..Default::default()
        };
        let dir = std::env::current_dir().unwrap();
        let dir = dir.to_str().unwrap();
        let info = abi::LoadInfo {
            size: size_of::<abi::LoadInfo>() as u32,
            plugin_dir: abi::Str::borrowed(dir),
        };
        let entries = [first::bamboo_plugin_v1(), second::bamboo_plugin_v1()];
        for (ptr, minor) in entries
            .into_iter()
            .zip([abi::ABI_MINOR, abi::ABI_MINOR + 1])
        {
            let host = abi::HostTable {
                abi_minor: minor,
                ..host
            };
            let desc = unsafe { &*ptr };
            assert_eq!(unsafe { (desc.on_load.unwrap())(&host, &info) }, Status::OK);
            assert_eq!(unsafe { (desc.on_enable.unwrap())() }, Status::OK);
        }
        for ptr in entries {
            assert_eq!(unsafe { ((*ptr).on_disable.unwrap())() }, Status::PANICKED);
            assert_eq!(
                unsafe { ((*ptr).on_disable.unwrap())() },
                Status::NO_CONTEXT
            );
        }
        // 上一局没走到停用，同一个进程里也能再装。 / Loads again even when never disabled.
        for _ in 0..2 {
            let load = unsafe { (*entries[0]).on_load.unwrap() };
            assert_eq!(unsafe { load(&host, &info) }, Status::OK);
        }
        assert_eq!(unsafe { ((*entries[0]).on_enable.unwrap())() }, Status::OK);
    }
}

mod scoreboard;
pub use scoreboard::{Objective, ScoreboardEdit, Team};
