//! 原生插件的登记与生命周期。/ Native plugin registration and lifecycle.
//! 只有骑乘 46、生物状态 163、164、166–169 和施法 176 的监听让持岛线程按实体线程数 0 执行整个实体阶段，各岛仍可并行；此时即使监听器只读，世界随机序列、随后方块随机刻和实体存档值也跟随精确驱动。其余实体事件保留配置的实体并行度，在原检查点或命令落地处同步询问持岛线程，空监听与无插件结果一致。
//! Only rides 46, mob state events 163, 164 and 166–169 and spell casts 176 select precise island-thread entity ticks, including their world random stream; islands can still run concurrently. Other entity events keep the configured entity parallelism and ask the island thread at the original check or where commands land, so an empty listener matches no plugin.
mod boss_bar;
mod combat;
mod context;
mod dev_state;
mod extensions;
pub use dev_state::{DEV_STATE_DIR, DEV_STATE_MARKER};
mod island_local;
mod persistent;
mod world_events;
pub use abi::DataTarget;
pub use abi::Status;
pub use world_events::Positions;
mod command;
pub use boss_bar::{BossBar, BossBarEdit};
pub use command::{
    ArgumentKind, Arguments, CommandNode, CommandScope, SuggestionRequest, Suggestions,
};
pub use context::{Api, BookPages, Entries, Event, EventData, ServerList, StatusPlayer};
pub use island_local::IslandLocal;
pub use mc_bamboo_plugin_abi as abi;
pub use persistent::{Compound, ItemCopy, PersistentKey, PersistentValue, SlotEdit, Tag};
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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
}

/// 插件自己的状态必须能由多个岛同时访问。 / State must support concurrent island callbacks.
pub trait Plugin: Send + Sync + Sized + 'static {
    /// 权限提供者回答一次玩家节点检查。 / Answer one named permission query as the provider.
    fn on_permission(&self, _: PermissionPlayer<'_>, _: &str, _: u64) -> Result<bool, Status> {
        Ok(false)
    }

    /// 读取配置并登记监听器。 / Read configuration and register listeners.
    fn on_load(registrar: &Registrar) -> Result<Self, Status>;
    /// 世界就绪，第一刻尚未开始。 / The world is ready, before the first tick.
    fn on_enable(&self) -> Status;
    /// 正常关服的最后一次存盘之前。 / Before the final save on normal shutdown.
    fn on_disable(&self) -> Status;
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
        // 先读共同前缀，尺寸足够才借完整结构。 / Read the size before borrowing the full record.
        if unsafe { host.cast::<u32>().read() } < size_of::<abi::HostTable>() as u32
            || unsafe { info.cast::<u32>().read() } < size_of::<abi::LoadInfo>() as u32
        {
            return Err(Status::TOO_OLD);
        }
        let host = unsafe { &*host };
        if !abi::supports_minor(host.abi_minor, abi::ABI_MINOR) {
            return Err(Status::INVALID);
        }
        let path = unsafe { (*info).plugin_dir.as_str() }.ok_or(Status::INVALID)?;
        let dir = PathBuf::from(path);
        if !dir.is_absolute() {
            return Err(Status::INVALID);
        }
        Ok(Self {
            dir,
            api: Api(*host, entries),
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
        let nodes: Vec<_> = nodes.iter().map(|n| n.to_abi(self.api.1)).collect();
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
        let nodes: Vec<_> = nodes.iter().map(|n| n.to_abi(self.api.1)).collect();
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
                logger.log(abi::LOG_ERROR, text);
            }
            // panic_any 的载荷也可能在析构时 panic。 / A panic payload can itself panic on drop.
            if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
                std::mem::forget(second);
            }
            Status::PANICKED
        }
    }
}

/// 导出宏的状态，每个入口独立。第二项是插件目录，开发重启存取状态用。
/// Per-entry state for the export macro; the second field is the plugin directory for dev state.
#[doc(hidden)]
pub struct Instance<P>(Mutex<Option<(Arc<P>, Logger)>>, Mutex<Option<PathBuf>>);

impl<P: Plugin> Instance<P> {
    #[doc(hidden)]
    pub const fn empty() -> Self {
        Self(Mutex::new(None), Mutex::new(None))
    }

    /// # Safety
    /// 两个参数都必须指向带有效尺寸前缀的契约记录，视图在本次调用内有效。
    /// Both pointers must identify ABI records with valid size prefixes and call-scoped views.
    pub unsafe fn load(
        &self,
        host: *const abi::HostTable,
        info: *const abi::LoadInfo,
        entries: Entries,
    ) -> Status {
        let reg = match unsafe { Registrar::read(host, info, entries) } {
            Ok(reg) => reg,
            Err(status) => return status,
        };
        guarded(Some(reg.log), || match P::on_load(&reg) {
            Ok(mut plugin) => {
                let mut active = self.0.lock().unwrap();
                if active.is_some() {
                    return Status::INVALID;
                }
                if let Some(state) = dev_state::read(&reg.dir, reg.log) {
                    plugin.restore_dev_state(&state);
                }
                *active = Some((Arc::new(plugin), reg.log));
                *self.1.lock().unwrap() = Some(reg.dir.clone());
                Status::OK
            }
            Err(status) if status != Status::OK => status,
            Err(_) => Status::INVALID,
        })
    }

    #[doc(hidden)]
    pub fn callback(&self, f: impl FnOnce(&P) -> Result<(), Status>) -> Status {
        guarded(None, || {
            let Some((plugin, log)) = self.0.lock().unwrap().clone() else {
                return Status::NO_CONTEXT;
            };
            guarded(Some(log), || f(&plugin).err().unwrap_or(Status::OK))
        })
    }
    /// # Safety
    /// 指针指向完整的对应事件，借用截至回调结束。 / The complete matching event is borrowed for this call.
    #[doc(hidden)]
    pub unsafe fn event(&self, p: *mut abi::EventHeader, user: u64, monitor: bool) -> Status {
        self.callback(|plugin| {
            let mut e = unsafe { context::event(p) }?;
            if monitor {
                plugin.on_monitor(&e, user)
            } else {
                plugin.on_event(&mut e, user)?;
                unsafe { (*p).flags = u16::from(e.cancelled()) };
                Ok(())
            }
        })
    }
    #[doc(hidden)]
    pub fn enable(&self) -> Status {
        let Some((plugin, log)) = self.0.lock().unwrap().clone() else {
            return Status::NO_CONTEXT;
        };
        guarded(Some(log), || {
            let status = guarded(Some(log), || plugin.on_enable());
            if status != Status::OK {
                self.0.lock().unwrap().take();
            }
            drop(plugin);
            status
        })
    }

    #[doc(hidden)]
    pub fn disable(&self) -> Status {
        let Some((plugin, log)) = self.0.lock().unwrap().take() else {
            return Status::NO_CONTEXT;
        };
        let status = guarded(Some(log), || plugin.on_disable());
        let dir = self.1.lock().unwrap().take();
        let saved = guarded(Some(log), || {
            if let Some(dir) = &dir {
                dev_state::save(dir, &*plugin, log);
            }
            Status::OK
        });
        let dropped = guarded(Some(log), || {
            drop(plugin);
            Status::OK
        });
        [status, saved, dropped]
            .into_iter()
            .find(|status| *status != Status::OK)
            .unwrap_or(Status::OK)
    }
}

/// 导出动态入口；静态测试可直接调用同一个 bamboo_plugin_v1。
/// 多个静态插件链接进同一测试时，用 static_when 指定取消符号导出的条件。
/// Export the library entry point, also callable directly from static tests. Use
/// `static_when = feature = "static-registration"` to link multiple plugins into one test.
#[macro_export]
macro_rules! export_plugin {
    ($plugin:ty) => {
        $crate::export_plugin!(@entry #[unsafe(no_mangle)] $plugin);
    };
    ($plugin:ty, static_when = $condition:meta) => {
        $crate::export_plugin!(@entry #[cfg_attr(not($condition), unsafe(no_mangle))] $plugin);
    };
    (@entry #[$export:meta] $plugin:ty) => {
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
                unsafe { INSTANCE.load(host, info,$crate::Entries{event,monitor,command,task,retired,parsed_command,suggestion,permission}) }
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
                INSTANCE.callback(|plugin| {
                    let subject = unsafe { subject.as_ref() }.ok_or(abi::Status::INVALID)?;
                    let key = unsafe { key.as_str() }.ok_or(abi::Status::INVALID)?;
                    let name = unsafe { subject.name.as_str() }.ok_or(abi::Status::INVALID)?;
                    if out.is_null() { return Err(abi::Status::INVALID); }
                    let player = $crate::PermissionPlayer {
                        player: subject.player, uuid: subject.uuid, name, level: subject.level,
                    };
                    let answer = <$plugin as $crate::Plugin>::on_permission(plugin, player, key, user)?;
                    unsafe { out.write(u8::from(answer)) };
                    Ok(())
                })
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
                abi_minor: abi::ABI_MINOR,
                on_load: Some(load),
                on_enable: Some(enable),
                on_disable: Some(disable),
            };
            &DESCRIPTOR
        }
    };
}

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
        }
    }
}

mod scoreboard;
pub use scoreboard::{Objective, ScoreboardEdit, Team};
