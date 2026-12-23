//! 一次装载里各处共用的东西，和所有回调的统一出口。
//! What one load shares, and the common exit of every callback.
use super::{
    error::{Error, Result},
    flow::{Alarm, Run},
    id::PlayerId,
    jobs::{Job, Roster},
    menu::Screen,
    messages::Messages,
    saved::Flush,
    text::Text,
};
use crate::{Api, Logger, Registrar, Status, abi, context::result, guarded};
use std::{
    any::TypeId,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

/// 装载一次就留下一份，到进程结束才走，和函数表一样：交给宿主的指针、票和远程句柄因此永远有效。
/// 插件状态、处理函数和闭包不在里面，停用时照常释放。
///
/// Each load leaves one behind until the process ends, like the function table, so pointers given
/// to the host, tickets and remote handles never dangle. The plugin's state, handlers and closures
/// live elsewhere and are freed when it is disabled.
pub struct Core {
    pub(super) api: Api,
    pub(super) registrar: Registrar,
    pub(super) log: Logger,
    pub(super) jobs: Roster<Job>,
    pub(super) flows: Roster<Run>,
    pub(super) alarms: Roster<Alarm>,
    pub(super) screens: Roster<dyn Screen>,
    /// 每名玩家一份的数据，下线时清。 / Per-player data cleared on quit.
    pub(super) forget: Mutex<Vec<Forget>>,
    /// 停用时要写完的数据。 / Data to finish writing when disabled.
    pub(super) saves: Mutex<Vec<Arc<dyn Flush>>>,
    pub(super) phrases: OnceLock<Messages>,
    /// 启用时先做的，例如打开货币。 / Done first when enabled, such as opening currencies.
    pub(super) openings: Mutex<Vec<Opening>>,
    /// 有任务因为关服作废过，之后投不出去的都是这个原因。
    /// A task was retired by the stop, which is then why nothing more can be submitted.
    pub(super) stopping: AtomicBool,
    plugin: OnceLock<Erased>,
}
pub(super) type Opening = Box<dyn FnOnce(Api) -> Result + Send>;
pub(super) type Forget = Box<dyn Fn(abi::Handle) + Send + Sync>;
struct Erased(*const (), TypeId);
// 只借出 `&P`，而 `P: Send + Sync`。 / Only lends `&P`, and `P: Send + Sync`.
unsafe impl Send for Erased {}
unsafe impl Sync for Erased {}

impl Core {
    pub(super) fn new(registrar: Registrar) -> &'static Self {
        Box::leak(Box::new(Self {
            api: registrar.api(),
            log: registrar.logger(),
            registrar,
            jobs: Roster::default(),
            flows: Roster::default(),
            alarms: Roster::default(),
            screens: Roster::default(),
            forget: Mutex::default(),
            saves: Mutex::default(),
            phrases: OnceLock::new(),
            openings: Mutex::default(),
            stopping: AtomicBool::new(false),
            plugin: OnceLock::new(),
        }))
    }
    pub(super) fn host(&self) -> &'static abi::HostTable {
        self.api.0
    }
    pub(super) fn seat_plugin<P: 'static>(&self, plugin: &Arc<P>) {
        let erased = Erased(Arc::as_ptr(plugin).cast(), TypeId::of::<P>());
        let _ = self.plugin.set(erased);
    }
    /// 取插件状态。闭包里标错类型时报错，不会错把别的类型借出去。
    /// The plugin's state. A closure naming the wrong type gets an error, never another type.
    pub(super) fn plugin<P: 'static>(&self) -> Result<&P> {
        match self.plugin.get() {
            Some(Erased(plugin, id)) if *id == TypeId::of::<P>() => {
                Ok(unsafe { &*plugin.cast::<P>() })
            }
            None => Err(early()),
            _ => Err(Error::new(
                "第一个参数的类型不是装着的这个插件 / the first parameter is not this plugin's type",
            )),
        }
    }
    pub(super) fn seated(&self) -> bool {
        self.plugin.get().is_some()
    }
    /// 流程要留着插件状态，所以多拿一份引用计数。
    /// Flows keep the state across steps and so take a reference count.
    pub(super) fn plugin_arc<P: 'static>(&self) -> Result<Arc<P>> {
        let plugin = std::ptr::from_ref(self.plugin::<P>()?);
        // 存进来的就是 `Arc::as_ptr`。 / What was stored is `Arc::as_ptr`.
        Ok(unsafe {
            Arc::increment_strong_count(plugin);
            Arc::from_raw(plugin)
        })
    }
    /// # Safety
    /// `P` 必须就是装载的插件类型。登记时由 `App<P>` 保证。
    /// `P` must be the loaded plugin's type, which `App<P>` ensures at registration.
    pub(super) unsafe fn plugin_unchecked<P>(&self) -> Option<&P> {
        let Erased(plugin, _) = self.plugin.get()?;
        Some(unsafe { &*plugin.cast::<P>() })
    }

    /// 同一个处理函数第 1、2、4、8……次失败才写日志，刷屏的错误不会淹掉别的。
    /// Logs a handler's failures number 1, 2, 4, 8 and so on, so a flood hides nothing else.
    fn report(&self, name: &str, strikes: &AtomicU32, listener: abi::Handle, e: &Error) -> Status {
        if e.routine() {
            return Status::OK;
        }
        if let Some(text) = e.spoken() {
            if listener == 0 {
                self.log.log(abi::LOG_INFO, &text.plain());
            } else {
                let _ = self.tell(listener, text);
            }
            return Status::OK;
        }
        let count = strikes.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        if count.is_power_of_two() {
            let again = match count {
                1 => String::new(),
                _ => format!(" (x{count})"),
            };
            self.log
                .log(abi::LOG_ERROR, &format!("{name} failed{again}: {e:?}"));
        }
        e.verdict()
    }
    /// 发给一名玩家；句柄 0 是所有人。 / To one player, or everyone for handle 0.
    pub(super) fn tell(&self, player: abi::Handle, text: &Text) -> Result<(), Status> {
        match text.as_plain() {
            Some(plain) => self.api.message(player, plain),
            None => self.api.message_json(player, &text.json()),
        }
    }
    /// 句柄换身份。借得到资料时一次就到，借不到再翻在线名单，任何线程都行。
    /// A handle's identity: one call where the player is readable, otherwise the online roster,
    /// which works on any thread.
    pub(super) fn identify(&self, player: abi::Handle) -> Option<PlayerId> {
        if player == 0 {
            return None;
        }
        if let Ok(info) = self.api.player(player) {
            return Some(info.uuid.into());
        }
        let all = self.api.online_players().ok()?;
        let row = all.iter().find(|row| row.player == player)?;
        Some(row.uuid.into())
    }
    /// 他现在的句柄，不在线是 0。 / The player's current handle, 0 when offline.
    pub(super) fn handle(&self, player: PlayerId) -> abi::Handle {
        let row = self.api.player_by_uuid(player.uuid());
        row.map_or(0, |row| row.player)
    }
    pub(super) fn language(&self, player: abi::Handle) -> String {
        let what = abi::PLAYER_TEXT_LANGUAGE;
        self.api.player_text(player, what).unwrap_or_default()
    }
    /// 一句文字，插件自己的在先，内置的在后；哪边都没有就是键名。句柄 0 是控制台。
    /// A phrase, the plugin's own before the built-in ones, or the key when neither has it. Handle 0
    /// is the console.
    pub(super) fn phrase(&self, listener: abi::Handle, key: &str, args: &[(&str, Text)]) -> Text {
        let own = self.phrases.get();
        let language = match listener {
            0 => own
                .and_then(Messages::console_language)
                .unwrap_or("zh_cn")
                .to_owned(),
            player => self.language(player),
        };
        own.and_then(|own| own.find(&language, key, args))
            .unwrap_or_else(|| super::messages::built_in().text(&language, key, args))
    }
}

pub(super) fn early() -> Error {
    Error::new(
        "`load` 还没返回，插件还没造出来：任务和流程放到 `enable` 里开始 / `load` has not returned the plugin yet: start tasks and flows in `enable`",
    )
}
pub(super) fn check(status: Status) -> Result<(), Status> {
    result(status)
}

/// 所有回调的统一出口。`Err` 记一行日志再交给宿主，宿主丢掉没提交的修改、计进插件的错误数；
/// panic 照宿主的规矩停用插件。
///
/// The common exit of every callback. An `Err` is logged and handed to the host, which drops
/// uncommitted edits and counts it; a panic disables the plugin by the host's own rule.
pub(super) fn guard(
    core: &Core,
    name: &str,
    strikes: &AtomicU32,
    f: impl FnOnce() -> Result,
    speaker: impl FnOnce() -> abi::Handle,
) -> Status {
    guarded(Some(core.log), || match f() {
        Ok(()) => Status::OK,
        Err(error) => core.report(name, strikes, speaker(), &error),
    })
}

/// 丢掉插件交来的值。析构里 panic 不能穿过 C 边界，否则整个进程都会中止。
/// Drops a value the plugin supplied. A panic in its destructor must not cross the C boundary,
/// which would abort the process.
pub(super) fn discard<T>(value: T) {
    guarded(None, || {
        drop(value);
        Status::OK
    });
}
