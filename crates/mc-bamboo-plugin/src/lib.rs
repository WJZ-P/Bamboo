//! 插件的发现、装载和生命周期。 / Native plugin discovery and lifecycle.
mod channels;
mod check;
mod command;
mod errors;
mod executor;
mod facts;
pub mod fields;
mod lanes;
mod logging;
mod manifest;
mod network;
mod noop;
mod report;
mod runtime;
pub mod shelf;
mod slow;
mod states;
pub mod words;
pub use command::{Argument, ArgumentValue, CommandNode, CommandTree, SuggestionInput};
pub use executor::{LISTING_CHECKS, LOGIN_CHECKS};
pub use facts::{BadLibrary, Layout, Need, PluginFacts};
pub use network::LoginCheck;
pub use noop::{
    air_veto_noop, attack_veto_noop, cancelling_noop, noop, parallel_noop, parity_from_env,
    spawn_veto_noop,
};
pub use report::{PluginDependency, PluginInfo, PluginSource, PluginState, Report, SkipReason};
pub use slow::{SLOW_DEBUG_NANOS, SLOW_WARN_NANOS, SLOW_WINDOW};
pub use states::format as format_state;
pub use states::parse as parse_state;
mod dev;
mod permissions;
pub use dev::{DEV_STATE_DIR, DEV_STATE_MARKER};
pub use permissions::valid_permission_key;
pub use runtime::TicketChange;
#[doc(hidden)]
pub use runtime::fault::explain;
pub use runtime::{
    BlocksAnywhere, BlocksContext, ChunkReader, EntitiesContext, MapRect, NameTagLayer,
    PlayersAnywhere, PlayersContext, Receipt, RegionsAnywhere, RegionsContext, ResourcePack,
    ServerAnywhere, ServerContext, StacksContext, Trade, Window, WindowCell,
};
pub use runtime::{
    Command, Context, Event, Lease, PENDING_TASKS, RetireReason, Scheduled, SlotChange, Target,
    addressed, caller, retire_reason,
};

pub use mc_bamboo_plugin_abi as abi;
use runtime::fault::traced;
use std::{
    cell::RefCell,
    mem::ManuallyDrop,
    path::{Path, PathBuf},
    sync::{
        Arc, OnceLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};
use tracing::error;

/// 编译目标决定包内动态库的位置。 / Build target selects the packaged library.
pub const TARGET: &str = env!("BAMBOO_PLUGIN_TARGET");

/// 冻结的监听登记，plugin 是装载序的下标。 / Frozen listener with its load-order index.
#[derive(Clone, Copy, Debug)]
pub struct Registration {
    /// 装载序号 / Plugin index.
    pub plugin: usize,
    /// 事件种类 / Event kind.
    pub kind: u16,
    /// 优先级 / Priority.
    pub priority: u8,
    /// 监听标志 / Listener flags.
    pub flags: u8,
    /// 指向常驻原生代码 / Resident native callback.
    pub call: abi::ListenerFn,
    /// 插件自己的值 / Opaque plugin cookie.
    pub user: u64,
    /// 只听自己圈的区域里的。 / Only what happens inside the plugin's own regions.
    pub within: bool,
}

/// 一个插件用 `listen_in` 听的事件，岛上有它的区域时才算进岛的监听位。
/// Events one plugin takes through `listen_in`; they join an island's bits only while the
/// island holds one of its regions.
#[derive(Clone, Copy, Debug)]
pub struct ScopedHooks {
    /// 装载序号 / Plugin index.
    pub plugin: usize,
    /// 事件 0–127 / Events 0–127.
    pub low: HookMask,
    /// 事件 128–255 / Events 128–255.
    pub high: ExtendedHooks,
}

/// 合岛时怎么并一个槽。 / How one slot is combined when islands merge.
#[derive(Clone, Copy, Debug)]
pub struct Merge {
    /// 装载序号 / Plugin index.
    pub plugin: usize,
    /// 槽号 / Slot number.
    pub slot: u64,
    call: abi::MergeFn,
    user: u64,
}

/// 成功完成装载的插件。 / A plugin that completed load.
pub struct Plugin {
    component: Option<abi::component::Instance>,
    pack_folder: std::path::PathBuf,
    extracted_pack: Option<Arc<manifest::package::Pack>>,
    id: String,
    disabled: AtomicBool,
    /// 停用的原因，只在停用时分配。 / Why it was disabled, allocated only then.
    failure: OnceLock<String>,
    /// 回调返回过的错误，第一次出错时才分配。 / Errors callbacks returned, allocated on the first.
    errors: OnceLock<Box<errors::Errors>>,
    /// `on_enable` 成功过，关服时要给它 `on_disable`。 / Enabled once, so shutdown owes it `on_disable`.
    started: AtomicBool,
    timers: runtime::timers::Timers,
    /// `remote` 给它的句柄。 / The handle `remote` issued to it.
    remote: OnceLock<abi::Handle>,
    /// 还在等的 `run_global` 一类任务和回执。岛被判死时丢掉的那几件不减，那时服务器已经在收场。
    /// Waiting tasks from `run_global` and its kin, and receipts. Those lost with an island declared dead stay
    /// counted; the server is already winding down by then.
    pending: AtomicUsize,
    next_ticket: std::sync::atomic::AtomicU64,
    meters: Meters,
    abi_minor: u16,
    logs: &'static logging::LogSites,
    enable: abi::LifecycleFn,
    disable: abi::LifecycleFn,
    slow: slow::SlowLog,
    /// 库里可选的统计入口，只有动态装载的库才可能有。 / The library's optional statistics entry.
    stats: OnceLock<StatsFn>,
}

/// 可选导出符号 `bamboo_plugin_stats_v1` 的签名：把插件自己的统计写成一段 UTF-8 文本（约定
/// 用 JSON）。缓冲不够时在 `len` 里写需要的长度并返回 `TOO_OLD`。它不在函数表和描述符里，
/// 没有这个符号的库照常装载；可以在任何线程、任何时候调用。
///
/// Signature of the optional exported symbol `bamboo_plugin_stats_v1`: it writes the
/// plugin's own statistics as UTF-8 text, JSON by convention. When the buffer is too small
/// it stores the needed length in `len` and returns `TOO_OLD`. It is outside the host table
/// and the descriptor, libraries without it load as before, and it may be called on any
/// thread at any time.
pub type StatsFn = unsafe extern "C" fn(out: *mut abi::TextBuffer) -> abi::Status;

/// 统计文本的长度上限。 / Upper bound on the statistics text.
const STATS_LIMIT: usize = 1 << 20;

/// 宿主内事件 0–127 的监听位。 / Host-only subscription bits for events 0–127.
pub type HookMask = u128;
const _: () = assert!(abi::EVENT_COUNT <= 256);

/// 事件 128–255 的监听位，随岛复制。 / Subscription bits for events 128–255, copied per island.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct ExtendedHooks([u64; 2]);

impl ExtendedHooks {
    /// 实体刻入口合并测位。 / Check both paths at the entity tick entry.
    #[inline]
    pub fn requires_entity_scope(&self) -> bool {
        let mask = abi::PRECISE_EXTENDED_EVENTS | abi::ORDERED_EXTENDED_EVENTS;
        self.0[0] & mask as u64 != 0 || self.0[1] & (mask >> 64) as u64 != 0
    }

    /// 高区的监听是否要求精确驱动。 / Whether an extended listener requires precise ticks.
    #[inline]
    pub fn requires_precise(&self) -> bool {
        let mask = abi::PRECISE_EXTENDED_EVENTS;
        self.0[0] & mask as u64 != 0 || self.0[1] & (mask >> 64) as u64 != 0
    }

    /// 两边的位都要。 / Bits of both.
    #[inline]
    #[must_use]
    pub fn union(self, other: Self) -> Self {
        Self([self.0[0] | other.0[0], self.0[1] | other.0[1]])
    }

    /// 去掉一个事件的位。 / Without one event's bit.
    #[must_use]
    pub fn without(mut self, kind: u16) -> Self {
        let index = usize::from(kind) - 128;
        self.0[index / 64] &= !(1 << (index % 64));
        self
    }

    fn insert(&mut self, kind: u16) {
        let index = usize::from(kind) - 128;
        self.0[index / 64] |= 1 << (index % 64);
    }

    /// 仅检查扩展区，区外返回假。 / Test an extended bit, returning false outside the extension.
    #[inline]
    pub fn contains(&self, kind: u16) -> bool {
        let index = usize::from(kind.wrapping_sub(128));
        self.0
            .get(index / 64)
            .is_some_and(|word| word & (1 << (index % 64)) != 0)
    }
}

/// 回调耗时每多少次抽一次。 / One timed callback in this many.
pub const TIMING_SAMPLE: u64 = 32;

/// 各岛的线程会同时进同一个插件的同一种回调。计数按线程分成这么多份，各写各的缓存行；
/// 要总数时加起来。
/// Island threads enter the same callback of one plugin together. Counters are split this
/// many ways by thread so each writes its own cache line; readers add them up.
const SHARDS: usize = 16;

fn shard() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! { static MINE: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) }; }
    MINE.with(|mine| {
        if mine.get() == usize::MAX {
            mine.set(NEXT.fetch_add(1, Ordering::Relaxed) % SHARDS);
        }
        mine.get()
    })
}

/// 一个插件全部回调的计数，用到哪一份才分配哪一份。 / One plugin's counters, allocated per shard on use.
#[derive(Default)]
struct Meters([OnceLock<Box<[Slot; runtime::CALLBACK_COUNT]>>; SHARDS]);

impl Meters {
    /// 本线程那一份。 / This thread's share.
    fn mine(&self) -> &[Slot; runtime::CALLBACK_COUNT] {
        self.0[shard()].get_or_init(|| Box::new(std::array::from_fn(|_| Slot::default())))
    }

    fn each(&self, kind: usize) -> impl Iterator<Item = &Slot> {
        self.0
            .iter()
            .filter_map(OnceLock::get)
            .map(move |slots| &slots[kind])
    }

    /// 还没回来的个数。 / Callbacks entered and not returned.
    fn active(&self, kind: usize) -> usize {
        self.each(kind)
            .map(|slot| slot.active.load(Ordering::SeqCst))
            .sum()
    }

    fn timing(&self, kind: usize) -> (u64, u64) {
        self.each(kind)
            .fold((0, 0), |total, slot| add(total, slot.timing()))
    }
}

/// 一种回调的在途数、次数和抽中的耗时。进回调时本来就要写在途数，次数和它在同一个对齐的
/// 32 字节块里，不多碰别的缓存行；块不跨行，和 `disabled` 这类每次都读的字段也不在一行。
/// 次数那一次 `fetch_add` 的返回值就是抽样序号，不另设计数器。
///
/// One callback kind's in-flight count, call count and sampled time. Entering a callback
/// already writes the in-flight count; the call count sits in the same aligned 32-byte
/// block, so no other cache line is touched, the block never straddles a line, and it
/// never shares one with read-every-time fields such as `disabled`. The value returned by
/// the count's `fetch_add` is the sample sequence; there is no separate counter.
#[derive(Default)]
#[repr(align(32))]
struct Slot {
    active: AtomicUsize,
    calls: AtomicU64,
    /// 抽中的回调自身耗时之和（纳秒）。 / Sum of sampled exclusive nanoseconds.
    sampled: AtomicU64,
}

impl Slot {
    /// 记一次回调，返回这一次要不要计时。 / Count one callback; whether to time it.
    fn count(&self) -> bool {
        self.calls
            .fetch_add(1, Ordering::Relaxed)
            .is_multiple_of(TIMING_SAMPLE)
    }

    fn sample(&self, nanos: u64) {
        self.sampled.fetch_add(nanos, Ordering::Relaxed);
    }

    fn timing(&self) -> (u64, u64) {
        (
            self.sampled
                .load(Ordering::Relaxed)
                .saturating_mul(TIMING_SAMPLE),
            self.calls.load(Ordering::Relaxed),
        )
    }
}

fn add((nanos, calls): (u64, u64), (more_nanos, more_calls): (u64, u64)) -> (u64, u64) {
    (
        nanos.saturating_add(more_nanos),
        calls.saturating_add(more_calls),
    )
}

impl Plugin {
    /// 清单标识符。 / Manifest identifier.
    pub fn id(&self) -> &str {
        &self.id
    }
    /// panic 或没能启用后停用，对所有线程可见。
    /// Disabled after a panic or a failed `on_enable`, visible on every thread.
    pub fn disabled(&self) -> bool {
        self.disabled.load(Ordering::Acquire)
    }

    /// 等着的少了一件。 / One fewer is waiting.
    fn settled(&self) {
        self.pending.fetch_sub(1, Ordering::Relaxed);
    }

    /// 启用成功，也还没轮到它的 `on_disable`。 / Enabled, and `on_disable` has not come yet.
    fn running(&self) -> bool {
        self.started.load(Ordering::Acquire)
    }

    /// 描述符声明的 ABI 小版本。 / The descriptor's ABI minor version.
    pub fn abi_minor(&self) -> u16 {
        self.abi_minor
    }

    /// 停用它的那次回调。 / The callback failure that disabled the plugin.
    pub fn failure(&self) -> Option<String> {
        self.failure.get().cloned()
    }

    /// 回调返回错误的次数。这些只算那一次没做成，插件没有停用。
    /// How many callbacks returned an error. Each only failed that call; none disabled the plugin.
    pub fn errors(&self) -> u64 {
        self.errors.get().map_or(0, |errors| errors.total())
    }

    /// 最近记进日志的错误：哪个回调、什么状态；没有时为空。
    /// The latest logged error, naming the callback and status, or empty.
    pub fn last_error(&self) -> String {
        self.errors.get().map_or_else(String::new, |e| e.last())
    }

    /// 回调累计耗时的估算（纳秒，不含嵌套进别的插件的部分）和精确的次数，不含
    /// `run_async` 任务（见 [`Self::async_timing`]）。每种回调每 [`TIMING_SAMPLE`] 次计一次
    /// 时，耗时按抽到的乘 [`TIMING_SAMPLE`] 估算。
    ///
    /// Estimated cumulative exclusive callback nanoseconds and the exact call count,
    /// excluding `run_async` tasks (see [`Self::async_timing`]). One callback of each kind
    /// in [`TIMING_SAMPLE`] is timed; the time is the sampled sum times [`TIMING_SAMPLE`].
    pub fn timing(&self) -> (u64, u64) {
        (0..runtime::CALLBACK_COUNT)
            .filter(|&kind| kind != runtime::ASYNC)
            .fold((0, 0), |total, kind| add(total, self.meters.timing(kind)))
    }

    /// 插件自己报告的统计文本；库没有统计入口、读取失败或不是 UTF-8 时为空。
    /// The plugin's self-reported statistics, empty when the library has no statistics
    /// entry, reading fails or the text is not UTF-8.
    pub fn stats(&self) -> String {
        let Some(read) = self.stats.get() else {
            return String::new();
        };
        let mut bytes = vec![0u8; 1024];
        loop {
            let mut out = abi::TextBuffer {
                ptr: bytes.as_mut_ptr(),
                capacity: bytes.len(),
                len: 0,
            };
            let status = unsafe { read(&mut out) };
            if status == abi::Status::TOO_OLD && out.len > bytes.len() && out.len <= STATS_LIMIT {
                bytes.resize(out.len, 0);
                continue;
            }
            if status != abi::Status::OK || out.len > bytes.len() {
                return String::new();
            }
            bytes.truncate(out.len);
            return String::from_utf8(bytes).unwrap_or_default();
        }
    }

    /// `run_async` 任务的耗时估算和精确次数，抽样同 [`Self::timing`]。
    /// Estimated time and exact count of `run_async` tasks, sampled as in [`Self::timing`].
    pub fn async_timing(&self) -> (u64, u64) {
        self.meters.timing(runtime::ASYNC)
    }

    /// 当前插件随附的数据包目录。 / Directory containing this plugin's bundled data pack.
    pub fn datapack(&self) -> &Path {
        self.extracted_pack
            .as_ref()
            .map_or(&self.pack_folder, |dir| dir.path())
    }

    /// 停用插件，只记第一个原因。 / Disable the plugin, keeping the first reason.
    fn stop(&self, callback: &str, reason: String) {
        error!(plugin = %self.id, callback, reason, "plugin disabled");
        // 先写原因再标停用，看到停用的人就读得到原因。
        // The reason goes first, so whoever sees it disabled can read why.
        self.failure.get_or_init(|| reason);
        self.disabled.store(true, Ordering::Release);
        words::note_stop();
    }

    /// 记下一次回调的结果：panic、没能启用、组件自己停了才停用，别的错误只算这一次没做成。
    /// Settle one callback: a panic, a failed `on_enable` or a stopped component disables the
    /// plugin; any other error only fails that call.
    fn settle(
        &self,
        kind: usize,
        label: Option<&str>,
        status: abi::Status,
        fault: Option<runtime::fault::Fault>,
    ) -> abi::Status {
        let callback = runtime::NAMES[kind];
        if self.component.is_some_and(|c| (c.failed)(c.index) != 0) {
            if !self.disabled() {
                self.stop(callback, format!("the component stopped in {callback}"));
            }
            return if status == abi::Status::OK {
                abi::Status::REFUSED
            } else {
                status
            };
        }
        match status {
            abi::Status::OK => {}
            abi::Status::PANICKED => self.stop(callback, format!("{callback} panicked")),
            // 关窗时自己回 REFUSED 是「不收，还给玩家」，不是出错。
            // REFUSED of its own on a close means "give the items back", not a failure.
            abi::Status::REFUSED
                if kind == usize::from(abi::WINDOW_CLOSE)
                    && fault.as_ref().is_none_or(|fault| !fault.refused()) => {}
            _ if kind == runtime::ENABLE => {
                let cause = runtime::fault::cause(fault);
                self.stop(
                    callback,
                    format!("{callback} returned {status} (last failed host call: {cause})"),
                );
            }
            _ => self
                .errors
                .get_or_init(Default::default)
                .note(&self.id, kind, label, status, fault),
        }
        status
    }
}

struct Frame {
    children: Vec<Frame>,
    /// 用 `provide_call` 发布的，和装载在前的插件已经占了的名字。
    /// Offers from `provide_call`, and names taken by plugins loaded earlier.
    offers: std::collections::BTreeMap<String, Provided>,
    offered: Vec<String>,
    channels: Vec<String>,
    plugin: Arc<Plugin>,
    index: usize,
    callback: &'static str,
    registrations: Option<Vec<Registration>>,
    merges: Vec<Merge>,
    /// `watch_blocks` 要的。 / What `watch_blocks` asked for.
    causes: u32,
    /// 世界目录，不存盘的世界没有。 / The world directory, absent for unsaved worlds.
    world: Option<Arc<Path>>,
    commands: Vec<Command>,
    trees: Vec<CommandTree>,
    /// 要占住原版短名的命令。 / Commands taking over a vanilla short name.
    overrides: Vec<String>,
    /// 别的插件已经占了的短名。 / Short names other plugins already took over.
    taken: Vec<String>,
    permissions: std::collections::BTreeMap<String, u8>,
    providing: Option<permissions::Provider>,
    provider_taken: bool,
    /// 装载时最后一次没做成的宿主调用。 / The last host call that failed while loading.
    fault: Option<runtime::fault::Fault>,
}

/// 一个能直接调的服务。 / One directly callable service.
#[derive(Clone, Copy)]
pub(crate) struct Provided {
    plugin: usize,
    version: u32,
    call: abi::ServiceCallFn,
    user: u64,
}

thread_local! { static CURRENT: RefCell<Option<Frame>> = const { RefCell::new(None) }; }

/// 本线程正在装载插件。 / Whether this thread is loading a plugin.
fn loading() -> bool {
    CURRENT.with(|current| current.try_borrow().map_or(true, |frame| frame.is_some()))
}

#[cold]
fn note_loading(call: &'static str, status: abi::Status, reason: Option<Box<str>>) {
    CURRENT.with_borrow_mut(|frame| {
        if let Some(frame) = frame {
            frame.fault = Some(runtime::fault::Fault::loading(call, status, reason));
        }
    });
}

/// 崩溃报告可读取本线程的插件和回调。 / Current plugin and callback for thread diagnostics.
pub fn current_callback() -> Option<(String, &'static str)> {
    runtime::current().or_else(|| {
        CURRENT.with_borrow(|frame| frame.as_ref().map(|f| (f.plugin.id.clone(), f.callback)))
    })
}

/// 正在装载的插件，和它走到了哪一步。`CURRENT` 有析构，信号处理函数里不能碰，所以另记一份。
/// The plugin being loaded and how far it got. `CURRENT` has a destructor and is off limits in a
/// signal handler, hence this second record.
#[derive(Clone, Copy)]
struct Loading {
    id: *const str,
    step: &'static str,
}
thread_local! { static LOADING: std::cell::Cell<Option<Loading>> = const { std::cell::Cell::new(None) }; }

impl Loading {
    fn during<R>(id: &str, step: &'static str, work: impl FnOnce() -> R) -> R {
        struct Restore(Option<Loading>);
        impl Drop for Restore {
            fn drop(&mut self) {
                LOADING.set(self.0);
            }
        }
        let _restore = Restore(LOADING.replace(Some(Self { id, step })));
        work()
    }
}

/// 把本线程正在跑的插件和回调告诉 `tell`，没有就返回假。只读已有的记录，不分配、不加锁，致命
/// 信号的处理函数里可以调。
/// Hands `tell` the plugin and callback running on this thread, or returns false without one. It
/// only reads existing records without allocating or locking, so fatal signal handlers may call it.
pub fn name_running_callback(tell: &mut dyn FnMut(&str, &'static str)) -> bool {
    if runtime::name_current(tell) {
        return true;
    }
    // 记录只在装载这一步之内有，借来的名字那时都还在。
    // A record only exists within its step, while the borrowed name is alive.
    let loading = LOADING.get();
    if let Some(Loading { id, step }) = loading {
        tell(unsafe { &*id }, step);
    }
    loading.is_some()
}

/// 各世界的插件表，只给卡死和崩溃报告看。 / Every world's plugin table, read by hang and crash reports.
static LIVE: std::sync::Mutex<Vec<std::sync::Weak<Frozen>>> = std::sync::Mutex::new(Vec::new());

/// 已经进去、还没回来的插件回调：插件、回调、个数。
/// Plugin callbacks entered and not yet returned: plugin, callback and count.
pub fn running_callbacks() -> Vec<(String, &'static str, usize)> {
    let tables: Vec<_> = {
        let mut live = LIVE
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        live.retain(|table| table.strong_count() != 0);
        live.iter().filter_map(std::sync::Weak::upgrade).collect()
    };
    tables.iter().flat_map(|table| table.running()).collect()
}

impl Frozen {
    fn running(&self) -> impl Iterator<Item = (String, &'static str, usize)> + '_ {
        self.plugins.iter().flat_map(|plugin| {
            runtime::active_callbacks(plugin)
                .map(|(callback, count)| (plugin.id.clone(), callback, count))
        })
    }
}

/// 写成日志里的一行：`插件 回调 ×个数`。 / One log line: `plugin callback xN`.
pub fn describe(running: impl IntoIterator<Item = (String, &'static str, usize)>) -> String {
    let list: Vec<_> = running
        .into_iter()
        .map(|(plugin, callback, count)| match count {
            1 => format!("{plugin} {callback}"),
            count => format!("{plugin} {callback} x{count}"),
        })
        .collect();
    list.join(", ")
}

fn invoke(frame: Frame, call: impl FnOnce() -> abi::Status) -> (abi::Status, Frame) {
    runtime::assert_callback_thread();
    let (plugin, callback) = (frame.plugin.clone(), frame.callback);
    let previous = CURRENT.replace(Some(frame));
    let status = Loading::during(&plugin.id, callback, call);
    let mut completed = CURRENT
        .replace(previous)
        .expect("回调上下文 / active callback");
    if status != abi::Status::OK {
        error!(plugin = %completed.plugin.id, callback = completed.callback, %status, last_failed_call = runtime::fault::cause(completed.fault.take()), "plugin failed to load");
    }
    (status, completed)
}

#[allow(clippy::too_many_arguments)]
fn load_frame(
    id: &str,
    dir: &str,
    minor: u16,
    enable: abi::LifecycleFn,
    disable: abi::LifecycleFn,
    extracted_pack: Option<Arc<manifest::package::Pack>>,
    index: usize,
    provider_taken: bool,
    component: Option<abi::component::Instance>,
    world: Option<Arc<Path>>,
) -> Frame {
    let plugin = Arc::new(Plugin {
        component,
        id: id.to_owned(),
        pack_folder: Path::new(dir).join("datapack"),
        extracted_pack,
        logs: logging::LogSites::for_id(id),
        disabled: AtomicBool::new(false),
        failure: OnceLock::new(),
        errors: OnceLock::new(),
        started: AtomicBool::new(false),
        timers: Default::default(),
        remote: OnceLock::new(),
        pending: AtomicUsize::new(0),
        next_ticket: std::sync::atomic::AtomicU64::new(0),
        meters: Meters::default(),
        abi_minor: minor,
        enable,
        disable,
        slow: slow::SlowLog::default(),
        stats: OnceLock::new(),
    });
    Frame {
        children: Vec::new(),
        offers: Default::default(),
        offered: Vec::new(),
        channels: Vec::new(),
        plugin,
        index,
        callback: "on_load",
        registrations: Some(Vec::new()),
        merges: Vec::new(),
        causes: 0,
        world,
        commands: Vec::new(),
        trees: Vec::new(),
        overrides: Vec::new(),
        taken: Vec::new(),
        permissions: Default::default(),
        providing: None,
        provider_taken,
        fault: None,
    }
}

// Child registration runs synchronously inside the adapter's load callback. Each child
// gets a separate frame, and only a successful load contributes commands and listeners.
unsafe extern "C" fn register_component(
    name: abi::Str,
    instance: abi::component::Instance,
    context: *mut core::ffi::c_void,
) -> abi::Status {
    let Some(name) = (unsafe { name.as_str() }).filter(|s| manifest::valid_id(s)) else {
        return abi::Status::INVALID;
    };
    // A dot cannot occur in a native plugin ID.
    let id = format!("wasm.{name}");
    let child = CURRENT.with_borrow(|f| {
        let parent = f.as_ref()?;
        if parent.plugin.id() != "wasm_host" || parent.children.iter().any(|c| c.plugin.id() == id)
        {
            return None;
        }
        let provider_taken = parent.provider_taken
            || parent.providing.is_some()
            || parent.children.iter().any(|c| c.providing.is_some());
        let dir = parent
            .plugin
            .pack_folder
            .parent()?
            .join("components")
            .join(name);
        let mut child = load_frame(
            &id,
            dir.to_str()?,
            parent.plugin.abi_minor,
            parent.plugin.enable,
            parent.plugin.disable,
            None,
            parent.index + 1 + parent.children.len(),
            provider_taken,
            Some(instance),
            parent.world.clone(),
        );
        child.offered.clone_from(&parent.offered);
        child.taken.clone_from(&parent.taken);
        for frame in std::iter::once(parent).chain(&parent.children) {
            child.offered.extend(frame.offers.keys().cloned());
            child.taken.extend(frame.overrides.iter().cloned());
        }
        Some(child)
    });
    let Some(child) = child else {
        return abi::Status::REFUSED;
    };
    let (status, child) = invoke(child, || unsafe { (instance.load)(context) });
    if status == abi::Status::OK {
        CURRENT.with_borrow_mut(|f| f.as_mut().unwrap().children.push(child));
    }
    status
}

unsafe extern "C" fn log(level: u8, text: abi::Str) -> abi::Status {
    let write = |plugin: &Plugin| {
        let Some(message) = (unsafe { text.as_str() }) else {
            return fail!(INVALID, "the message is not valid UTF-8");
        };
        plugin.logs.write(level, message);
        abi::Status::OK
    };
    traced!(runtime::with_logger(write).unwrap_or_else(|| {
        CURRENT.with_borrow(|frame| {
            frame
                .as_ref()
                .map_or(abi::Status::NO_CONTEXT, |f| write(&f.plugin))
        })
    }))
}
unsafe extern "C" fn command(
    name: abi::Str,
    level: u8,
    call: Option<abi::CommandFn>,
    user: u64,
) -> abi::Status {
    traced!(CURRENT.with_borrow_mut(|frame| {
        let Some(frame) = frame else {
            return abi::Status::NO_CONTEXT;
        };
        let refused = |name, problem| command::refused(&frame.plugin.id, 0, name, problem);
        let (Some(name), Some(call)) = (unsafe { name.as_str() }, call) else {
            return refused("", "the name is not UTF-8 or there is no function to call");
        };
        if let Some(problem) = command::word_problem(name) {
            return refused(name, problem);
        }
        if level > 4 {
            return refused(name, "the permission level is 0-4");
        }
        if frame.commands.iter().any(|cmd| cmd.name == name)
            || frame.trees.iter().any(|tree| tree.nodes[0].name == name)
        {
            return refused(name, command::TAKEN);
        }
        frame.commands.push(Command {
            name: name.to_owned(),
            level,
            call,
            user,
            plugin: frame.index,
        });
        abi::Status::OK
    }))
}

unsafe extern "C" fn listen(
    kind: u16,
    priority: u8,
    flags: u8,
    call: Option<abi::ListenerFn>,
    user: u64,
) -> abi::Status {
    traced!(CURRENT.with_borrow_mut(|frame| {
        let Some(frame) = frame else {
            return abi::Status::NO_CONTEXT;
        };
        let Some(pending) = &mut frame.registrations else {
            return abi::Status::NO_CONTEXT;
        };
        let Some(call) = call else {
            return fail!(INVALID, "there is no function to call");
        };
        if usize::from(kind) >= abi::EVENT_COUNT
            || priority > abi::MONITOR
            || flags & !abi::IGNORE_CANCELLED != 0
        {
            return fail!(
                INVALID,
                "event {kind}, priority {priority} or flags {flags} do not exist in this version"
            );
        }
        pending.push(Registration {
            plugin: frame.index,
            kind,
            priority,
            flags,
            call,
            user,
            within: false,
        });
        abi::Status::OK
    }))
}

static HOST: abi::HostTable = abi::HostTable {
    size: size_of::<abi::HostTable>() as u32,
    abi_minor: abi::ABI_MINOR,
    log: Some(log),
    listen: Some(listen),
    command: Some(command),
    player_info: Some(runtime::player_info),
    player_name: Some(runtime::player_name),
    message: Some(runtime::message),
    read_block: Some(runtime::read_block),
    write_block: Some(runtime::write_block),
    find_block: Some(runtime::find_block),
    block_name: Some(runtime::block_name),
    game_tick: Some(runtime::game_tick),
    register_channel: Some(channels::register_channel),
    player_channel: Some(runtime::player_channel),
    send_payload: Some(runtime::send_payload),
    run_async: Some(runtime::run_async),
    run_global: Some(runtime::run_global),
    run_at: Some(runtime::run_at),
    run_on_player: Some(runtime::run_on_player),
    health: Some(runtime::health),
    set_health: Some(runtime::set_health),
    food: Some(runtime::food),
    set_food: Some(runtime::set_food),
    experience: Some(runtime::experience),
    set_experience: Some(runtime::set_experience),
    set_game_mode: Some(runtime::set_game_mode),
    effect: Some(runtime::effect),
    add_effect: Some(runtime::add_effect),
    remove_effect: Some(runtime::remove_effect),
    kick: Some(runtime::kick),
    title: Some(runtime::title),
    action_bar: Some(runtime::action_bar),
    sound: Some(runtime::sound),
    particles: Some(runtime::particles),
    request_teleport: Some(runtime::request_teleport),
    run_on_entity: Some(runtime::run_on_entity),
    entity_by_uuid: Some(runtime::entity_by_uuid),
    entity_by_id: Some(runtime::entity_by_id),
    entity_subject: Some(runtime::entity_subject),
    entity_velocity: Some(runtime::entity_velocity),
    set_entity_velocity: Some(runtime::set_entity_velocity),
    set_entity_position: Some(runtime::set_entity_position),
    set_entity_type: Some(runtime::set_entity_type),
    entity_health: Some(runtime::entity_health),
    set_entity_health: Some(runtime::set_entity_health),
    entity_name: Some(runtime::entity_name),
    set_entity_name: Some(runtime::set_entity_name),
    entity_tags: Some(runtime::entity_tags),
    set_entity_tag: Some(runtime::set_entity_tag),
    spawn_entity: Some(runtime::spawn_entity),
    remove_entity: Some(runtime::remove_entity),
    ride_entity: Some(runtime::ride_entity),
    island_random: Some(runtime::island_random),
    island_value: Some(runtime::island_value),
    set_island_value: Some(runtime::set_island_value),
    item_from_slot: Some(runtime::items::item_from_slot),
    item_to_slot: Some(runtime::items::item_to_slot),
    item_new: Some(runtime::items::item_new),
    item_info: Some(runtime::items::item_info),
    item_count: Some(runtime::items::item_count),
    item_encode: Some(runtime::items::item_encode),
    item_decode: Some(runtime::items::item_decode),
    item_component: Some(runtime::items::item_component),
    set_item_component: Some(runtime::items::set_item_component),
    persistent_get: Some(runtime::items::persistent_get),
    persistent_set: Some(runtime::items::persistent_set),
    persistent_remove: Some(runtime::items::persistent_remove),
    persistent_has: Some(runtime::items::persistent_has),
    persistent_keys: Some(runtime::items::persistent_keys),
    read_block_entity: Some(runtime::read_block_entity),
    write_block_entity: Some(runtime::write_block_entity),
    container_slot: Some(runtime::container_slot),
    set_container_slot: Some(runtime::set_container_slot),
    biome: Some(runtime::biome),
    heightmap: Some(runtime::heightmap),
    command_tree: Some(command::command_tree),
    run_exclusive: Some(runtime::run_exclusive),
    acquire_chunk_ticket: Some(runtime::acquire_chunk_ticket),
    release_chunk_ticket: Some(runtime::release_chunk_ticket),
    world_stats: Some(runtime::world_stats),
    inventory_slot: Some(runtime::inventory_slot),
    set_inventory_slot: Some(runtime::set_inventory_slot),
    chat_replace: Some(runtime::chat_replace),
    chat_decorate: Some(runtime::chat_decorate),
    scoreboard_read: Some(runtime::scoreboard_read),
    scoreboard_write: Some(runtime::scoreboard_write),
    tab_header_footer: Some(runtime::tab_header_footer),
    tab_display_name: Some(runtime::tab_display_name),
    boss_bar_read: Some(runtime::boss_bar_read),
    boss_bar_write: Some(runtime::boss_bar_write),
    chat_decorate_inline: Some(runtime::chat_decorate_inline),
    permission_node: Some(permissions::permission_node),
    permission_provider: Some(permissions::permission_provider),
    has_permission: Some(runtime::has_permission),
    permission_tree: Some(command::permission_tree),
    event_blocks: Some(runtime::event_blocks),
    set_event_blocks: Some(runtime::set_event_blocks),
    event_amount: Some(runtime::event_amount),
    set_event_amount: Some(runtime::set_event_amount),
    event_items: Some(runtime::event_items),
    set_event_items: Some(runtime::set_event_items),
    context_kind: Some(runtime::queries::context_kind),
    owns_chunk: Some(runtime::queries::owns_chunk),
    players_in: Some(runtime::queries::players_in),
    registry_id: Some(runtime::queries::registry_id),
    registry_key: Some(runtime::queries::registry_key),
    in_tag: Some(runtime::queries::in_tag),
    parse_state: Some(runtime::queries::parse_state),
    format_state: Some(runtime::queries::format_state),
    snapshot_blocks: Some(runtime::queries::snapshot_blocks),
    item_matches: Some(runtime::items::item_matches),
    commit_slots: Some(runtime::items::commit_slots),
    schedule: Some(runtime::timers::schedule),
    cancel_task: Some(runtime::timers::cancel_task),
    show_dialog: Some(runtime::show_dialog),
    entity_ai: Some(runtime::entity_ai),
    set_entity_ai: Some(runtime::set_entity_ai),
    open_chest: Some(runtime::items::open_chest),
    chest_user: Some(runtime::chest_user),
    finish_chest: Some(runtime::finish_chest),
    entity_target: Some(runtime::entity_target),
    set_entity_target: Some(runtime::set_entity_target),
    clear_entity_target: Some(runtime::clear_entity_target),
    entities_in: Some(runtime::queries::entities_in),
    raycast_entity: Some(runtime::queries::raycast_entity),
    attribute: Some(runtime::combat::attribute),
    set_attribute_base: Some(runtime::combat::set_attribute_base),
    reset_attribute_base: Some(runtime::combat::reset_attribute_base),
    attribute_modifier: Some(runtime::combat::attribute_modifier),
    set_attribute_modifier: Some(runtime::combat::set_attribute_modifier),
    remove_attribute_modifier: Some(runtime::combat::remove_attribute_modifier),
    clear_attribute_modifiers: Some(runtime::combat::clear_attribute_modifiers),
    equipment_drop_chance: Some(runtime::combat::equipment_drop_chance),
    set_equipment_drop_chance: Some(runtime::combat::set_equipment_drop_chance),
    reset_equipment_drop_chance: Some(runtime::combat::reset_equipment_drop_chance),
    mob_flags: Some(runtime::combat::mob_flags),
    set_mob_flag: Some(runtime::combat::set_mob_flag),
    air_supply: Some(runtime::combat::air_supply),
    set_air_supply: Some(runtime::combat::set_air_supply),
    freeze_ticks: Some(runtime::combat::freeze_ticks),
    set_freeze_ticks: Some(runtime::combat::set_freeze_ticks),
    fire_ticks: Some(runtime::combat::fire_ticks),
    set_fire_ticks: Some(runtime::combat::set_fire_ticks),
    damage_cooldown: Some(runtime::combat::damage_cooldown),
    set_damage_cooldown: Some(runtime::combat::set_damage_cooldown),
    absorption: Some(runtime::combat::absorption),
    set_absorption: Some(runtime::combat::set_absorption),
    fall_distance: Some(runtime::combat::fall_distance),
    set_fall_distance: Some(runtime::combat::set_fall_distance),
    is_grounded: Some(runtime::combat::is_grounded),
    hurt_ticks: Some(runtime::combat::hurt_ticks),
    last_damage: Some(runtime::combat::last_damage),
    eye_location: Some(runtime::combat::eye_location),
    entity_bounds: Some(runtime::combat::entity_bounds),
    player_exhaustion: Some(runtime::combat::player_exhaustion),
    set_player_exhaustion: Some(runtime::combat::set_player_exhaustion),
    event_damage: Some(runtime::combat::event_damage),
    set_event_damage: Some(runtime::combat::set_event_damage),
    damage_source: Some(runtime::combat::damage_source),
    can_navigate_to: Some(runtime::extensions::can_navigate_to),
    navigate_to: Some(runtime::extensions::navigate_to),
    navigation: Some(runtime::extensions::navigation),
    navigation_node: Some(runtime::extensions::navigation_node),
    stop_navigation: Some(runtime::extensions::stop_navigation),
    pause_navigation: Some(runtime::extensions::pause_navigation),
    resume_navigation: Some(runtime::extensions::resume_navigation),
    set_navigation_speed: Some(runtime::extensions::set_navigation_speed),
    set_home: Some(runtime::extensions::set_home),
    home: Some(runtime::extensions::home),
    clear_home: Some(runtime::extensions::clear_home),
    return_home: Some(runtime::extensions::return_home),
    look_at: Some(runtime::extensions::look_at),
    mob_jump: Some(runtime::extensions::mob_jump),
    add_goal: Some(runtime::extensions::add_goal),
    goal: Some(runtime::extensions::goal),
    set_goal_enabled: Some(runtime::extensions::set_goal_enabled),
    set_goal_priority: Some(runtime::extensions::set_goal_priority),
    remove_goal: Some(runtime::extensions::remove_goal),
    goal_count: Some(runtime::extensions::goal_count),
    clear_goals: Some(runtime::extensions::clear_goals),
    world_clock: Some(runtime::extensions::world_clock),
    set_world_time: Some(runtime::extensions::set_world_time),
    add_world_time: Some(runtime::extensions::add_world_time),
    set_clock_rate: Some(runtime::extensions::set_clock_rate),
    set_clock_paused: Some(runtime::extensions::set_clock_paused),
    world_weather: Some(runtime::extensions::world_weather),
    set_weather: Some(runtime::extensions::set_weather),
    world_border: Some(runtime::extensions::world_border),
    set_border_center: Some(runtime::extensions::set_border_center),
    set_border_size: Some(runtime::extensions::set_border_size),
    set_border_damage: Some(runtime::extensions::set_border_damage),
    set_border_warning: Some(runtime::extensions::set_border_warning),
    hide_from: Some(runtime::extensions::hide_from),
    show_to: Some(runtime::extensions::show_to),
    is_hidden_from: Some(runtime::extensions::is_hidden_from),
    is_hidden_by_me: Some(runtime::extensions::is_hidden_by_me),
    hidden_count: Some(runtime::extensions::hidden_count),
    clear_hidden: Some(runtime::extensions::clear_hidden),
    plugin_count: Some(runtime::extensions::plugin_count),
    plugin_id: Some(runtime::extensions::plugin_id),
    plugin_enabled: Some(runtime::extensions::plugin_enabled),
    register_service: Some(runtime::extensions::register_service),
    unregister_service: Some(runtime::extensions::unregister_service),
    service_provider: Some(runtime::extensions::service_provider),
    service_version: Some(runtime::extensions::service_version),
    service_request: Some(runtime::extensions::service_request),
    service_next: Some(runtime::extensions::service_next),
    service_sender: Some(runtime::extensions::service_sender),
    service_payload: Some(runtime::extensions::service_payload),
    service_reply: Some(runtime::extensions::service_reply),
    service_response: Some(runtime::extensions::service_response),
    service_cancel: Some(runtime::extensions::service_cancel),
    service_pending: Some(runtime::extensions::service_pending),
    open_currency: Some(runtime::extensions::open_currency),
    currency_provider: Some(runtime::extensions::currency_provider),
    currency_decimals: Some(runtime::extensions::currency_decimals),
    account: Some(runtime::extensions::account),
    balance: Some(runtime::extensions::balance),
    can_afford: Some(runtime::extensions::can_afford),
    deposit: Some(runtime::extensions::deposit),
    withdraw: Some(runtime::extensions::withdraw),
    transfer: Some(runtime::extensions::transfer),
    transaction_id: Some(runtime::extensions::transaction_id),
    currency_accounts: Some(runtime::extensions::currency_accounts),
    currency_supply: Some(runtime::extensions::currency_supply),
    player_view: Some(runtime::players::player_view),
    player_text: Some(runtime::players::player_text),
    online_players: Some(runtime::players::online_players),
    find_player: Some(runtime::players::find_player),
    player_by_uuid: Some(runtime::players::player_by_uuid),
    known_name: Some(runtime::players::known_name),
    set_held_slot: Some(runtime::players::set_held_slot),
    set_flight: Some(runtime::players::set_flight),
    respawn: Some(runtime::players::respawn),
    effects: Some(runtime::players::effects),
    capture_player: Some(runtime::players::capture_player),
    restore_player: Some(runtime::players::restore_player),
    player_spawn: Some(runtime::players::player_spawn),
    set_player_spawn: Some(runtime::players::set_player_spawn),
    set_hidden: Some(runtime::server::set_hidden),
    set_sees_hidden: Some(runtime::server::set_sees_hidden),
    set_name_tag: Some(runtime::server::set_name_tag),
    set_tab_order: Some(runtime::server::set_tab_order),
    open_player: Some(runtime::players::open_player),
    close_player: Some(runtime::players::close_player),
    title_json: Some(runtime::players::title_json),
    clear_title: Some(runtime::players::clear_title),
    action_bar_json: Some(runtime::players::action_bar_json),
    kick_json: Some(runtime::players::kick_json),
    set_sidebar: Some(runtime::players::set_sidebar),
    show_experience: Some(runtime::players::show_experience),
    show_blocks: Some(runtime::blocks::show_blocks),
    particles_at: Some(runtime::blocks::particles_at),
    sound_at: Some(runtime::blocks::sound_at),
    send_resource_pack: Some(runtime::players::send_resource_pack),
    remove_resource_pack: Some(runtime::players::remove_resource_pack),
    spawn_entity_data: Some(runtime::entities::spawn_entity_data),
    entity_data: Some(runtime::entities::entity_data),
    merge_entity_data: Some(runtime::entities::merge_entity_data),
    set_entity_rotation: Some(runtime::entities::set_entity_rotation),
    damage: Some(runtime::entities::damage),
    push: Some(runtime::entities::push),
    raycast_block: Some(runtime::entities::raycast_block),
    is_free: Some(runtime::entities::is_free),
    teleport: Some(runtime::entities::teleport),
    mount: Some(runtime::entities::mount),
    vehicle_of: Some(runtime::entities::vehicle_of),
    passengers_of: Some(runtime::entities::passengers_of),
    leashed_by: Some(runtime::entities::leashed_by),
    give_item: Some(runtime::stacks::give_item),
    take_items: Some(runtime::stacks::take_items),
    count_items: Some(runtime::stacks::count_items),
    drop_item: Some(runtime::stacks::drop_item),
    set_cooldown: Some(runtime::stacks::set_cooldown),
    cooldown: Some(runtime::stacks::cooldown),
    give_experience: Some(runtime::stacks::give_experience),
    damage_item: Some(runtime::stacks::damage_item),
    roll_loot: Some(runtime::stacks::roll_loot),
    event_weapon: Some(runtime::entities::event_weapon),
    event_item_copy: Some(runtime::stacks::event_item_copy),
    set_event_item_copies: Some(runtime::stacks::set_event_item_copies),
    event_grid: Some(runtime::stacks::event_grid),
    set_event_result: Some(runtime::stacks::set_event_result),
    set_event_sign_lines: Some(runtime::server::set_event_sign_lines),
    set_event_vector: Some(runtime::entities::set_event_vector),
    set_death_outcome: Some(runtime::entities::set_death_outcome),
    chat_recipients: Some(runtime::server::chat_recipients),
    chat_content: Some(runtime::server::chat_content),
    set_event_text: Some(runtime::server::set_event_text),
    deny_login_json: Some(runtime::server::deny_login_json),
    open_window: Some(runtime::stacks::open_window),
    window_item: Some(runtime::stacks::window_item),
    set_window_slots: Some(runtime::stacks::set_window_slots),
    window_text: Some(runtime::stacks::window_text),
    close_window: Some(runtime::stacks::close_window),
    open_merchant: Some(runtime::stacks::open_merchant),
    dimension_key: Some(runtime::regions::dimension_key),
    find_dimension: Some(runtime::regions::find_dimension),
    dimensions: Some(runtime::regions::dimensions),
    dimension_info: Some(runtime::regions::dimension_info),
    game_rule: Some(runtime::regions::game_rule),
    set_game_rule: Some(runtime::regions::set_game_rule),
    world_spawn: Some(runtime::regions::world_spawn),
    set_world_spawn: Some(runtime::regions::set_world_spawn),
    block_info: Some(runtime::blocks::block_info),
    turn_state: Some(runtime::blocks::turn_state),
    block_entities_in: Some(runtime::blocks::block_entities_in),
    fill_blocks: Some(runtime::blocks::fill_blocks),
    write_area: Some(runtime::blocks::write_area),
    write_blocks: Some(runtime::blocks::write_blocks),
    capture_structure: Some(runtime::blocks::capture_structure),
    decode_structure: Some(runtime::blocks::decode_structure),
    encode_structure: Some(runtime::blocks::encode_structure),
    structure_info: Some(runtime::blocks::structure_info),
    free_structure: Some(runtime::blocks::free_structure),
    place_structure: Some(runtime::blocks::place_structure),
    set_biome: Some(runtime::blocks::set_biome),
    when_loaded: Some(runtime::regions::when_loaded),
    acquire_chunk_ticket_at: Some(runtime::regions::acquire_chunk_ticket_at),
    chunk_tickets: Some(runtime::regions::chunk_tickets),
    watch_region: Some(runtime::regions::watch_region),
    unwatch_region: Some(runtime::regions::unwatch_region),
    listen_in: Some(runtime::regions::listen_in),
    watch_blocks: Some(runtime::blocks::watch_blocks),
    create_map: Some(runtime::blocks::create_map),
    paint_map: Some(runtime::blocks::paint_map),
    send_map: Some(runtime::blocks::send_map),
    island_time_left: Some(runtime::regions::island_time_left),
    server_metrics: Some(runtime::regions::server_metrics),
    read_chunk: Some(runtime::blocks::read_chunk),
    regenerate_chunk: Some(runtime::blocks::regenerate_chunk),
    reply: Some(runtime::server::reply),
    sender_info: Some(runtime::server::sender_info),
    run_command: Some(runtime::server::run_command),
    permission_node_at: Some(runtime::server::permission_node_at),
    refresh_commands: Some(runtime::server::refresh_commands),
    override_command: Some(runtime::server::override_command),
    share_currency: Some(runtime::ledger::share_currency),
    currency_top: Some(runtime::ledger::currency_top),
    sync_currency: Some(runtime::ledger::sync_currency),
    provide_call: Some(runtime::ledger::provide_call),
    call_service: Some(runtime::ledger::call_service),
    remote: Some(runtime::server::remote),
    remote_schedule: Some(runtime::server::remote_schedule),
    remote_log: Some(runtime::server::remote_log),
    run_together: Some(runtime::regions::run_together),
    retire_reason: Some(runtime::regions::retire_reason),
    last_error: Some(runtime::server::last_error),
    on_islands_merged: Some(runtime::regions::on_islands_merged),
    world_directory: Some(runtime::regions::world_directory),
};

/// 在世界打开前暂存登记，供动态装载和进程内测试共用。
/// Load-time builder shared by dynamic discovery and in-process tests.
#[derive(Default)]
pub struct Loader {
    channels: channels::Channels,
    plugins: Vec<Arc<Plugin>>,
    listeners: Vec<Registration>,
    merges: Vec<Merge>,
    /// 每个插件一格，次序同 `plugins`。 / One per plugin, in the order of `plugins`.
    causes: Vec<u32>,
    commands: Vec<Command>,
    trees: Vec<CommandTree>,
    /// 短名归哪个插件，先装的得到。 / Who took over a short name; the first loaded wins.
    overrides: std::collections::BTreeMap<String, usize>,
    permissions: std::collections::BTreeMap<String, u8>,
    provider: Option<permissions::Provider>,
    offers: std::collections::BTreeMap<String, Provided>,
    directory: Option<PathBuf>,
    world: Option<Arc<Path>>,
    /// 有包没装上也算，`/plugins` 才说得出原因。 / Set even when nothing loaded, for `/plugins`.
    report: Option<Report>,
}

/// 装载被拒的原因。 / Why loading was refused.
struct Refusal {
    abi: bool,
    facts: Option<PluginFacts>,
    message: String,
}

impl From<String> for Refusal {
    fn from(message: String) -> Self {
        Self {
            abi: false,
            facts: None,
            message,
        }
    }
}

impl From<&str> for Refusal {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

/// 一个插件登记的命令、权限和通道名，给状态快照。 / Names one plugin registered, for snapshots.
struct Registered {
    commands: Vec<String>,
    permissions: Vec<String>,
    channels: Vec<String>,
}

impl Loader {
    /// 指定插件所在的 `plugins/` 目录，开发重启的状态目录建在它下面。动态发现自动设置；
    /// 静态登记的测试要试开发重启时手动设。
    /// Set the `plugins/` directory holding the dev restart state. Discovery sets it;
    /// statically registered tests set it to exercise a dev restart.
    pub fn set_directory(&mut self, plugins: &Path) {
        self.directory = Some(plugins.to_owned());
    }

    /// 指定世界目录，`on_load` 里的 `world_directory` 按它算。不设就是不存盘的世界。
    /// Set the world directory that `world_directory` answers from during `on_load`; without one
    /// the world is not saved.
    pub fn set_world(&mut self, world: &Path) {
        self.world = std::path::absolute(world).ok().map(Into::into);
    }

    /// 使用同一个登记过程装载一个静态或动态描述符。
    /// Load one static or dynamic descriptor through the same registration path.
    ///
    /// # Safety
    /// 描述符正确对齐，前缀大小真实。插件函数遵守 ABI，代码在进程内永久有效。
    /// The descriptor must be aligned with a truthful size prefix. Callbacks must obey the
    /// contract and their code must stay resident for the life of the process.
    pub unsafe fn register(
        &mut self,
        id: &str,
        dir: &Path,
        ptr: *const abi::PluginDescriptor,
    ) -> Result<(), String> {
        unsafe { self.register_package(id, dir, ptr, None) }
            .map(drop)
            .map_err(|refusal| refusal.message)
    }

    unsafe fn register_package(
        &mut self,
        id: &str,
        dir: &Path,
        ptr: *const abi::PluginDescriptor,
        extracted_pack: Option<Arc<manifest::package::Pack>>,
    ) -> Result<Registered, Refusal> {
        if !manifest::valid_id(id) || self.plugins.iter().any(|p| p.id == id) {
            return Err(format!("invalid or duplicate plugin id: {id}").into());
        }
        let dir = std::path::absolute(dir).map_err(|e| e.to_string())?;
        let dir = dir.to_str().ok_or("plugin directory is not valid UTF-8")?;
        // 旧插件只分配 1.0 前缀，表尾追加后仍然只读已验证的字段。 / Older plugins allocate only the 1.0 prefix.
        const PREFIX: usize = std::mem::offset_of!(abi::PluginDescriptor, on_disable)
            + size_of::<Option<abi::LifecycleFn>>();
        if ptr.is_null() || unsafe { ptr.cast::<u32>().read() } < PREFIX as u32 {
            return Err("missing or truncated plugin descriptor".into());
        }
        let (major, minor) = unsafe { ((*ptr).abi_major, (*ptr).abi_minor) };
        if major != abi::ABI_MAJOR || !abi::supports_minor(abi::ABI_MINOR, minor) {
            return Err(Refusal {
                abi: true,
                facts: Some(PluginFacts::abi(format!("{major}.{minor}"))),
                message: format!(
                    "plugin ABI {major}.{minor} does not match host {}.{}",
                    abi::ABI_MAJOR,
                    abi::ABI_MINOR
                ),
            });
        }
        let load = unsafe { (*ptr).on_load }.ok_or("missing on_load")?;
        let enable = unsafe { (*ptr).on_enable }.ok_or("missing on_enable")?;
        let disable = unsafe { (*ptr).on_disable }.ok_or("missing on_disable")?;
        let info = abi::component::Bridge {
            base: abi::LoadInfo {
                size: if id == "wasm_host" {
                    size_of::<abi::component::Bridge>() as u32
                } else {
                    size_of::<abi::LoadInfo>() as u32
                },
                plugin_dir: abi::Str::borrowed(dir),
            },
            register: register_component,
            current: runtime::current_component,
        };
        let mut frame = load_frame(
            id,
            dir,
            minor,
            enable,
            disable,
            extracted_pack,
            self.plugins.len(),
            self.provider.is_some(),
            None,
            self.world.clone(),
        );
        frame.offered = self.offers.keys().cloned().collect();
        frame.taken = self.overrides.keys().cloned().collect();
        let (status, mut frame) =
            invoke(frame, || unsafe { load(&HOST, (&raw const info).cast()) });
        if status != abi::Status::OK {
            return Err(format!("on_load returned {status}").into());
        }
        let children = std::mem::take(&mut frame.children);
        let mut registered = Registered {
            commands: frame
                .commands
                .iter()
                .map(|c| c.name.clone())
                .chain(frame.trees.iter().map(|t| t.nodes[0].name.clone()))
                .collect(),
            permissions: frame.permissions.keys().cloned().collect(),
            channels: frame.channels.clone(),
        };
        self.install_frame(frame);
        for child in children {
            registered
                .commands
                .extend(child.commands.iter().map(|c| c.name.clone()));
            registered
                .commands
                .extend(child.trees.iter().map(|t| t.nodes[0].name.clone()));
            registered
                .permissions
                .extend(child.permissions.keys().cloned());
            registered.channels.extend(child.channels.iter().cloned());
            self.install_frame(child);
        }
        Ok(registered)
    }

    fn install_frame(&mut self, frame: Frame) {
        debug_assert_eq!(frame.index, self.plugins.len());
        let id = frame.plugin.id();
        self.channels.install(frame.index, frame.channels);
        for (node, level) in frame.permissions {
            match self.permissions.entry(node) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(level);
                }
                std::collections::btree_map::Entry::Occupied(entry) => {
                    tracing::warn!(
                        plugin = id,
                        node = entry.key(),
                        "permission node already registered"
                    );
                }
            }
        }
        if let Some(provider) = frame.providing {
            self.provider = Some(provider);
        }
        self.offers.extend(frame.offers);
        self.commands.extend(frame.commands);
        self.trees.extend(frame.trees);
        for root in frame.overrides {
            match self.overrides.entry(root) {
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(frame.index);
                }
                std::collections::btree_map::Entry::Occupied(entry) => tracing::warn!(
                    plugin = id,
                    command = entry.key(),
                    owner = self.plugins[*entry.get()].id(),
                    "another plugin already took over this command"
                ),
            }
        }
        self.plugins.push(frame.plugin);
        self.listeners.extend(frame.registrations.unwrap());
        self.merges.extend(frame.merges);
        self.causes.push(frame.causes);
    }

    fn open(
        &mut self,
        candidate: &manifest::Candidate,
        library: &Path,
    ) -> Result<Registered, Refusal> {
        // 即使入口被拒绝，库的初始化器也可能已登记线程局部析构。
        // Even a rejected entry's library initializer may have registered thread-local destructors.
        // 打开时就会跑库自己的初始化代码。 / Opening already runs the library's own initializers.
        let opened = Loading::during(&candidate.manifest.id, "library start-up", || unsafe {
            libloading::Library::new(library)
        });
        let lib = ManuallyDrop::new(opened.map_err(|e| e.to_string())?);
        let entry =
            unsafe { lib.get::<abi::EntryFn>(b"bamboo_plugin_v1\0") }.map_err(|e| e.to_string())?;
        let registered = unsafe {
            self.register_package(
                &candidate.manifest.id,
                &candidate.dir,
                entry(),
                candidate.extracted_pack.clone(),
            )
        }?;
        if let Ok(stats) = unsafe { lib.get::<StatsFn>(b"bamboo_plugin_stats_v1\0") }
            && let Some(plugin) = self
                .plugins
                .iter()
                .find(|p| p.id() == candidate.manifest.id)
        {
            let _ = plugin.stats.set(*stats);
        }
        Ok(registered)
    }

    /// 结束登记。没有成功装载的插件、也没有要说明的包时不分配表。
    /// Finish registration, allocating no table without loaded plugins or packages to report.
    pub fn freeze(mut self) -> Option<HookTable> {
        if self.plugins.is_empty() && self.report.is_none() {
            return None;
        }
        self.listeners
            .sort_by_key(|l| (l.kind, l.priority, l.plugin));
        let offsets = std::array::from_fn(|kind| {
            self.listeners
                .partition_point(|registration| usize::from(registration.kind) < kind)
        });
        let mut hook_mask = self.channels.mask();
        let mut extended = ExtendedHooks::default();
        let mut scoped: Vec<ScopedHooks> = Vec::new();
        for listener in &self.listeners {
            let (low, high) = if listener.within {
                let found = scoped.iter().position(|s| s.plugin == listener.plugin);
                let index = found.unwrap_or_else(|| {
                    scoped.push(ScopedHooks {
                        plugin: listener.plugin,
                        low: 0,
                        high: ExtendedHooks::default(),
                    });
                    scoped.len() - 1
                });
                let scope = &mut scoped[index];
                (&mut scope.low, &mut scope.high)
            } else {
                (&mut hook_mask, &mut extended)
            };
            if listener.kind < 128 {
                *low |= 1 << listener.kind;
            } else {
                high.insert(listener.kind);
            }
        }
        scoped.sort_by_key(|scope| scope.plugin);
        let plugins = self.plugins.len();
        let frozen = Arc::new(Frozen {
            platform: runtime::platform::Platform::new(self.offers),
            anywhere: Default::default(),
            channels: self.channels,
            executor: Default::default(),
            offsets,
            hook_mask,
            extended,
            scoped: scoped.into_boxed_slice(),
            merges: self.merges.into_boxed_slice(),
            causes: self.causes.into_boxed_slice(),
            plugins: self.plugins.into_boxed_slice(),
            listeners: self.listeners.into_boxed_slice(),
            commands: self.commands.into_boxed_slice(),
            trees: self.trees.into_boxed_slice(),
            overrides: self.overrides,
            permissions: self.permissions,
            provider: self.provider,
            enabled: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            directory: self.directory,
            news: words::News::new(plugins),
            report: self.report,
        });
        LIVE.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(Arc::downgrade(&frozen));
        Some(HookTable {
            frozen,
            parity: false,
            #[cfg(feature = "test-observer")]
            observer: None,
        })
    }
}

/// 扫描指定的 plugins 目录，在调用线程装载、登记后冻结。
/// Discover, load and freeze plugins on the calling thread.
pub fn discover(directory: &Path) -> Option<HookTable> {
    discover_all(directory).hooks
}

/// 一次发现的结果。 / The result of one discovery.
pub struct Discovery {
    /// 冻结表。一个都没装上、但 `plugins/` 里有东西时是空表：命令还在，说得出为什么。
    /// The frozen table. It is empty when `plugins/` holds things but none loaded, so that the
    /// command to ask why still exists.
    pub hooks: Option<HookTable>,
    /// `plugins/` 里有包（装上或跳过）或放错的东西时的报告。
    /// The report when `plugins/` held any package or something misplaced.
    pub report: Option<Report>,
}

/// 同 [`discover`]，另外给出每个包的报告。`plugins/` 不存在、为空或没有任何清单时两项都是
/// `None`，不分配。
/// Like [`discover`], also reporting every package; both are `None` without packages.
pub fn discover_all(directory: &Path) -> Discovery {
    discover_with(directory, None, false)
}

/// 开发重启在同一进程里重新装载：每个库先拷到新路径再打开，改过的代码才会生效；旧映像留在
/// 内存里（泄漏），只限开发用。
/// Reload within one process for a dev restart: every library is copied to a fresh path so
/// changed code takes effect. The old images stay mapped (a leak); for development only.
pub fn discover_fresh(directory: &Path) -> Discovery {
    discover_with(directory, None, true)
}

/// 同 [`discover_all`]（`fresh` 时同 [`discover_fresh`]），并让插件在 `on_load` 里就查得到
/// `world` 里自己的数据目录。
/// As [`discover_all`], or [`discover_fresh`] when `fresh`, with plugins able to find their data
/// directory inside `world` from `on_load` on.
pub fn discover_for_world(directory: &Path, world: Option<&Path>, fresh: bool) -> Discovery {
    discover_with(directory, world, fresh)
}

/// 世界里存着各插件数据的目录，相对世界目录。 / Where plugins keep their data, relative to the world.
pub const WORLD_DATA: &str = "data/bamboo_plugins";

/// `world` 里插件 `id` 的数据目录。插件 ID 只有小写字母、数字、下划线，组件前面多一段 `wasm.`，
/// 都走不出这个目录。
/// The data directory of plugin `id` inside `world`. IDs hold only lowercase letters, digits and
/// underscores, components with `wasm.` in front, so none can leave it.
pub fn world_directory(world: &Path, id: &str) -> PathBuf {
    debug_assert!(manifest::valid_id(id.strip_prefix("wasm.").unwrap_or(id)));
    world.join(WORLD_DATA).join(id)
}

fn discover_with(directory: &Path, world: Option<&Path>, fresh: bool) -> Discovery {
    shelf::Shelf::new(directory).settle();
    let manifest::Found {
        candidates,
        skipped,
    } = manifest::find(directory, false);
    let strays = words::strays(directory);
    if candidates.is_empty() && skipped.is_empty() && strays.is_empty() {
        return Discovery {
            hooks: None,
            report: None,
        };
    }
    let copies = fresh.then(|| dev::Copies::new(directory));
    let carried = dev::State::open(directory);
    let mut loader = Loader::default();
    loader.set_directory(directory);
    if let Some(world) = world {
        loader.set_world(world);
    }
    let mut entries = Vec::with_capacity(candidates.len() + skipped.len());
    let mut libraries = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let id = &candidate.manifest.id;
        let mut info = report::PluginInfo::from_manifest(
            Some(&candidate.manifest),
            id,
            candidate.source.clone(),
            PluginState::Enabled,
        )
        .with_pack(candidate.has_pack);
        info.digest.clone_from(&candidate.digest);
        libraries.push(candidate.library.clone());
        let loaded = if let Some(dep) = candidate
            .manifest
            .dependencies
            .keys()
            .find(|dep| !loader.plugins.iter().any(|p| &p.id == *dep))
        {
            error!(plugin = %id, dependency = %dep, "required plugin did not load");
            Err((
                SkipReason::Dependency,
                format!("required plugin {dep} did not load"),
            ))
        } else {
            let library = match &copies {
                Some(copies) => copies.copy(&candidate),
                None => Ok(candidate.library.clone()),
            };
            library
                .map_err(Refusal::from)
                .and_then(|library| loader.open(&candidate, &library))
                .map_err(|refusal| {
                    error!(plugin = %id, reason = %refusal.message, "cannot load plugin");
                    let kind = if refusal.abi {
                        SkipReason::Abi
                    } else {
                        SkipReason::LoadFailed
                    };
                    info.facts = refusal.facts.or_else(|| {
                        let data = std::fs::read(&candidate.library).ok()?;
                        let (why, found) = check::problem(&data)?;
                        Some(PluginFacts::BadLibrary { why, found })
                    });
                    (kind, refusal.message)
                })
        };
        let live = match loaded {
            Ok(registered) => {
                let plugin = loader
                    .plugins
                    .iter()
                    .find(|p| p.id() == id)
                    .expect("刚装上的插件");
                info.abi = format!("{}.{}", abi::ABI_MAJOR, plugin.abi_minor);
                info.commands = registered.commands;
                info.permissions = registered.permissions;
                info.channels = registered.channels;
                carried.consumed(id);
                if id == "wasm_host" {
                    for guest in loader.plugins.iter().filter(|p| p.component.is_some()) {
                        carried.consumed(guest.id());
                    }
                }
                Some(Arc::clone(plugin))
            }
            Err((reason, detail)) => {
                // 没装上的插件不提供数据包。 / A plugin that did not load provides no pack.
                info.datapack = None;
                info.state = PluginState::Skipped { reason, detail };
                None
            }
        };
        // 组件只住在 `wasm_host` 里。 / Components live in `wasm_host` only.
        let components = loader
            .plugins
            .iter()
            .filter(|p| id == "wasm_host" && live.is_some() && p.component.is_some())
            .cloned()
            .collect();
        entries.push(report::Entry {
            info,
            live,
            components,
        });
    }
    carried.finish();
    let mut skipped: Vec<_> = skipped.iter().map(manifest::Skipped::info).collect();
    skipped.sort_by(|a, b| a.id.cmp(&b.id));
    entries.extend(skipped.into_iter().map(|info| report::Entry {
        info,
        live: None,
        components: Box::default(),
    }));
    // 先看清缺什么、绕成什么圈，下面写给服主的话要用。
    // What is missing and what forms a ring comes first; the owner's wording below needs it.
    facts::explain(&mut entries.iter_mut().map(|e| &mut e.info).collect::<Vec<_>>());
    manifest::package::tidy_cache(directory, &libraries);
    let report = Report::new(entries, strays);
    loader.report = Some(report.clone());
    Discovery {
        hooks: loader.freeze(),
        report: Some(report),
    }
}

/// 只读扫描 `plugins/`：解析清单、检查依赖和当前平台的库，不装载、不解压、不写文件。
/// 服务器没在运行时给桌面端看。
/// Read-only scan of `plugins/`: parse manifests, check dependencies and libraries without
/// loading, extracting or writing anything. For the desktop while the server is stopped.
pub fn scan(directory: &Path) -> Vec<PluginInfo> {
    try_scan(directory).unwrap_or_default()
}

/// Like `scan`, but report directory enumeration errors separately from
/// skipped packages so a preflight never reports an unreadable folder as empty.
pub fn try_scan(directory: &Path) -> std::io::Result<Vec<PluginInfo>> {
    // 界面隔几秒就看一次，同样的话不能每次都进日志；结果里都写着。
    // The UI looks every few seconds and must not log the same each time; the result has it all.
    tracing::dispatcher::with_default(&tracing::Dispatch::none(), || {
        manifest::try_find(directory, true).map(scan_info)
    })
}

fn scan_info(found: manifest::Found) -> Vec<PluginInfo> {
    let manifest::Found {
        candidates,
        skipped,
    } = found;
    let mut infos: Vec<_> = candidates
        .into_iter()
        .map(|c| {
            let mut info = PluginInfo::from_manifest(
                Some(&c.manifest),
                &c.manifest.id,
                c.source,
                PluginState::Ready,
            )
            .with_pack(c.has_pack);
            info.digest = c.digest;
            info
        })
        .collect();
    let mut rest: Vec<_> = skipped.iter().map(manifest::Skipped::info).collect();
    rest.sort_by(|a, b| a.id.cmp(&b.id));
    infos.extend(rest);
    facts::explain(&mut infos.iter_mut().collect::<Vec<_>>());
    infos
}

/// 成功装载的插件与不可变监听登记。 / Loaded plugins and immutable registrations.
#[derive(Clone)]
pub struct HookTable {
    frozen: Arc<Frozen>,
    parity: bool,
    #[cfg(feature = "test-observer")]
    observer: Option<Arc<EventObserver>>,
}

struct Frozen {
    platform: runtime::platform::Platform,
    anywhere: runtime::Sources,
    channels: channels::Channels,
    executor: executor::Executor,
    offsets: [usize; abi::EVENT_COUNT + 1],
    hook_mask: HookMask,
    extended: ExtendedHooks,
    scoped: Box<[ScopedHooks]>,
    merges: Box<[Merge]>,
    causes: Box<[u32]>,
    plugins: Box<[Arc<Plugin>]>,
    listeners: Box<[Registration]>,
    commands: Box<[Command]>,
    trees: Box<[CommandTree]>,
    overrides: std::collections::BTreeMap<String, usize>,
    permissions: std::collections::BTreeMap<String, u8>,
    provider: Option<permissions::Provider>,
    enabled: AtomicBool,
    stopped: AtomicBool,
    ready: AtomicBool,
    /// 动态发现时的 `plugins/` 目录；静态登记没有。 / `plugins/` of a dynamic discovery.
    directory: Option<PathBuf>,
    news: words::News,
    report: Option<Report>,
}

#[cfg(feature = "test-observer")]
type EventObserver = dyn Fn(u16, bool) + Send + Sync;

impl HookTable {
    /// 所有启用回调均已返回。 / All enable callbacks have returned.
    pub fn ready(&self) -> bool {
        self.frozen.ready.load(Ordering::Acquire)
    }

    /// 这张表里已经进去、还没回来的回调：插件、回调、个数。
    /// Callbacks of this table entered and not yet returned: plugin, callback and count.
    pub fn running(&self) -> impl Iterator<Item = (String, &'static str, usize)> + '_ {
        self.frozen.running()
    }

    /// 动态发现的插件和没装上的包；静态登记的没有。
    /// Discovered plugins and packages that did not load; none for static registration.
    pub fn report(&self) -> Option<&Report> {
        self.frozen.report.as_ref()
    }

    /// 每个插件现在怎样，没装上的包也在内。不碰盘，不进插件。
    /// How each plugin is doing, packages that did not load included. Touches neither the disk nor
    /// any plugin.
    pub fn rows(&self) -> Vec<words::Row> {
        self.report()
            .map_or_else(|| words::live_rows(self.plugins()), Report::rows)
    }

    /// 上次问过以后新停用的插件。没有新的时只读一个原子数。
    /// Plugins stopped since the last call. Reads one atomic number when there are none.
    pub fn newly_stopped(&self) -> Vec<(String, words::Trouble)> {
        self.frozen.news.take(&self.frozen.plugins)
    }

    /// 对拍表不发布命令。 / Parity tables do not publish commands.
    pub fn parity(&self) -> bool {
        self.parity
    }

    /// 观察测试世界已经分发完的事件。 / Observe events after dispatch in test worlds.
    #[cfg(feature = "test-observer")]
    pub fn observe_events(&mut self, observer: impl Fn(u16, bool) + Send + Sync + 'static) {
        self.observer = Some(Arc::new(observer));
    }

    /// 成功装载的插件，按装载序排列。 / Plugins in load order.
    pub fn plugins(&self) -> &[Arc<Plugin>] {
        &self.frozen.plugins
    }
    /// 依次按种类、优先级、装载序、登记序排列。 / Kind, priority, load order, then registration order.
    pub fn listeners(&self) -> &[Registration] {
        &self.frozen.listeners
    }

    /// 低 128 位里全服都听的那些，在建岛时复制；按区域听的见 [`Self::scoped_hooks`]。
    /// Low 128 bits heard everywhere, copied when creating a region; see [`Self::scoped_hooks`]
    /// for the rest.
    pub fn hook_mask(&self) -> HookMask {
        self.frozen.hook_mask
    }

    /// 扩展监听位，在建岛时复制。 / Extended bits, copied when creating a region.
    pub fn extended_hooks(&self) -> ExtendedHooks {
        self.frozen.extended
    }

    /// 用 `listen_in` 的插件，每个一条。 / One entry per plugin using `listen_in`.
    pub fn scoped_hooks(&self) -> &[ScopedHooks] {
        &self.frozen.scoped
    }

    /// 合岛时要插件来并的槽。 / Slots plugins combine when islands merge.
    pub fn merges(&self) -> &[Merge] {
        &self.frozen.merges
    }

    /// 这个插件用 `watch_blocks` 要的 `1 << CAUSE_*`，停用了就是零。
    /// The `1 << CAUSE_*` this plugin asked for with `watch_blocks`, zero once it is disabled.
    pub fn watched_causes(&self, plugin: usize) -> u32 {
        if self.frozen.plugins[plugin].disabled() {
            0
        } else {
            self.frozen.causes[plugin]
        }
    }

    /// 有没有插件听这种事件，按区域听的也算。
    /// Whether any plugin takes this event, inside regions or everywhere.
    #[inline]
    pub fn listens(&self, kind: u16) -> bool {
        !self.listeners_for(kind).is_empty()
            // 网络通道不登记监听器也占一位。 / Channels take a bit without a listener.
            || kind < 128 && self.frozen.hook_mask & (1 << kind) != 0
    }

    /// 指定事件的有序监听器；未知种类返回空切片。
    /// Ordered listeners of one event, or an empty slice for an unknown kind.
    pub fn listeners_for(&self, kind: u16) -> &[Registration] {
        let index = usize::from(kind);
        match self.frozen.offsets.get(index..index + 2) {
            Some([start, end]) => &self.frozen.listeners[*start..*end],
            _ => &[],
        }
    }

    /// 在世界主控线程上、第一刻开始前调用一次。 / Run once on the master before the first tick.
    pub fn enable(&self) {
        self.enable_with(&mut ());
    }

    /// 使用已打开世界的主控上下文。 / Enable with the opened world's master context.
    pub fn enable_with(&self, ctx: &mut dyn Context) {
        if self.frozen.enabled.swap(true, Ordering::AcqRel) {
            return;
        }
        for (i, p) in self.frozen.plugins.iter().enumerate() {
            let status = self.lifecycle_context(i, true, ctx, p.enable);
            p.started
                .store(status == abi::Status::OK, Ordering::Release);
        }
        self.frozen.ready.store(true, Ordering::Release);
    }
    /// 登记过的权限节点和缺省等级，按名字排。 / Registered nodes with their default levels, by name.
    pub fn permission_nodes(&self) -> impl Iterator<Item = (&str, u8)> {
        self.frozen
            .permissions
            .iter()
            .map(|(node, level)| (node.as_str(), *level))
    }
    /// 有答得出「没有意见」的权限提供者。1.4 以前的只会答是或否，不拿原版命令去问，免得它们没见过的
    /// 节点一律答否、把原版命令全关掉。旧组件由组件宿主替它们答没有意见。
    ///
    /// Whether a provider that can abstain is registered. Providers older than 1.4 only answer yes
    /// or no and are not asked about vanilla commands, or their "no" to nodes they never heard of
    /// would switch every one off. The component host abstains for older components.
    pub fn provider_abstains(&self) -> bool {
        let provider = self.frozen.provider.as_ref();
        provider.is_some_and(|provider| self.frozen.plugins[provider.owner].abi_minor() >= 4)
    }
    /// 用 `override_command` 占住这个短名的插件。 / The plugin that took over this short name.
    pub fn overrides(&self, root: &str) -> Option<usize> {
        self.frozen.overrides.get(root).copied()
    }
    /// 全部占住的短名和占它的插件。 / Every name taken over, with the plugin behind it.
    pub fn overridden(&self) -> impl Iterator<Item = (&str, usize)> {
        self.frozen
            .overrides
            .iter()
            .map(|(root, plugin)| (root.as_str(), *plugin))
    }

    /// 停用已启用的插件。 / Disable enabled plugins.
    pub fn disable(&self) {
        self.disable_with(&mut ());
    }

    /// 在最终存盘前逆序停用。运行中 panic 过的插件也有这一次，好把攒着的数据写出去；没启用
    /// 成功的没有。仍在原生回调中的插件保持常驻。
    /// Disable in reverse before saving. A plugin that panicked while running still gets this
    /// call to write out what it holds; one that never enabled does not. Plugins still
    /// executing native code are retained.
    pub fn disable_with(&self, ctx: &mut dyn Context) {
        if !self.frozen.enabled.load(Ordering::Acquire)
            || self.frozen.stopped.swap(true, Ordering::SeqCst)
        {
            return;
        }
        self.stop_async();
        for (i, p) in self.frozen.plugins.iter().enumerate().rev() {
            if let Some(callback) = runtime::busy(p) {
                tracing::warn!(
                    plugin = p.id(),
                    callback,
                    "plugin callback still running; skipping disable"
                );
            } else if p.running() && (p.component.is_none() || !p.disabled()) {
                self.lifecycle_context(i, false, ctx, p.disable);
            }
            // 先装的后停，停用时还能调它们的服务；停过的就不能再叫了。
            // Earlier plugins stop later and still answer calls until then; stopped ones do not.
            p.started.store(false, Ordering::Release);
        }
        self.frozen.platform.close();
    }
}

#[cfg(test)]
mod tests;
