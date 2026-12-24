//! 原生插件的入口和回调：装载 guest、登记、把每个回调转给对应的 guest。
//! Native entry points and callbacks: loading guests, registering and routing every
//! callback to its guest.
use crate::{
    clock, convert,
    exports::{Entry, Exports, event_name},
    guest::{self, Guest, Lease, Skip, Wait},
    limits,
    state::{Edits, Shared, State, SuggestOut, Warning, token_guest},
    wit,
};
use mc_bamboo_plugin_abi::{self as abi, Status};
use parking_lot::Mutex;
use std::{
    collections::HashMap,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicPtr, Ordering},
    },
};
use wasmtime::{Config, Engine, Store};

/// 一条登记：原生回调的 `user` 是它在表里的下标。
/// One registration; the native callback's `user` is its index in the table.
#[derive(Clone, Copy)]
struct Binding {
    guest: u32,
    user: u64,
}

/// 一次装载的全部状态。装载结束后不再改动；停用后整个留在内存里，晚到的回调读到的仍是
/// 有效数据。
/// Everything of one load. Immutable once loading ends and left in memory after disable,
/// so a late callback still reads valid data.
struct Host {
    guests: Box<[Option<Guest>]>,
    bindings: Box<[Binding]>,
    failures: Box<[Failure]>,
}

/// 一个没装上的组件。 / A component that did not load.
pub(crate) struct Failure {
    pub id: String,
    pub reason: String,
}

struct Loading {
    bindings: Vec<Binding>,
    /// 根命令名和登记它的 guest。 / Root command names and the guests that registered them.
    commands: HashMap<String, String>,
    /// 正在装载的 guest 已经登记了多少条。 / Registrations of the guest being loaded.
    current: usize,
}

static TABLE: OnceLock<abi::HostTable> = OnceLock::new();
static CURRENT_COMPONENT: OnceLock<extern "C" fn() -> u32> = OnceLock::new();
static ENGINE: OnceLock<Engine> = OnceLock::new();
static HOST: AtomicPtr<Host> = AtomicPtr::new(std::ptr::null_mut());
static LOADING: Mutex<Option<Loading>> = Mutex::new(None);
/// 装载以后才发布的服务。`user` 是下标加上 [`LATE_BIT`]。
/// Services published after loading; their `user` is the index plus [`LATE_BIT`].
static LATE: Mutex<Vec<Binding>> = Mutex::new(Vec::new());
const LATE_BIT: u64 = 1 << 63;

/// 原生宿主的函数表。 / The native host table.
pub(crate) fn table() -> Option<&'static abi::HostTable> {
    TABLE.get()
}

fn current() -> Option<&'static Host> {
    // 装载好的状态从不释放。 / A loaded state is never freed.
    unsafe { HOST.load(Ordering::Acquire).as_ref() }
}

/// 当前装着的 guest。 / The guests currently loaded.
pub(crate) fn guests() -> impl Iterator<Item = &'static Guest> {
    current()
        .into_iter()
        .flat_map(|host| host.guests.iter().flatten())
}

/// 没装上的组件和原因。 / The components that did not load, with the reasons.
pub(crate) fn failures() -> &'static [Failure] {
    current().map_or(&[], |host| &host.failures)
}

fn activity() -> (u64, bool) {
    let mut calls = 0;
    let mut running = guest::busy();
    for guest in guests() {
        calls += guest.calls();
        running |= guest.running();
    }
    (calls, running)
}

pub(crate) fn log(level: u8, text: &str) {
    if let Some(log) = table().and_then(|table| table.log) {
        unsafe { log(level, abi::Str::borrowed(text)) };
    }
}

/// 跑一个原生回调的主体。本库自己的 panic 记进日志，回调仍然报告成功。
/// Run the body of a native callback. A panic of this library is logged while the callback
/// still reports success.
fn guarded(what: &str, body: impl FnOnce()) -> Status {
    answered(what, || {
        body();
        Status::OK
    })
}

/// 同上，主体的状态原样交给原生宿主：它丢掉这一次的修改、记日志、计数，组件照常工作。
/// As above, passing the body's status on: the native host drops that call's edits, logs and
/// counts it, and the component keeps running.
fn answered(what: &str, body: impl FnOnce() -> Status) -> Status {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|_| {
        log(abi::LOG_ERROR, &format!("internal error in {what}"));
        Status::OK
    })
}

/// 事件导出出错时，取负后的低 8 位是状态码，这一位表示出错之前已经取消了事件。
/// When an event export fails, the low byte of the negated value is the status and this bit
/// tells that the event had been cancelled before the error.
const FAILED_CANCELLED: u32 = 0x100;

/// 事件导出的返回值换成事件的新标志和状态。出错时只能加上取消，不能撤掉前面的监听器设好的：
/// 早先的 SDK 出错只返回取负的状态码，不带 [`FAILED_CANCELLED`]，看不出它有没有改过取消位。
/// Turn an event export's result into the event's new flags and a status. A failure may add a
/// veto but never lift one set by an earlier listener: older SDKs return just the negated
/// status without [`FAILED_CANCELLED`], which says nothing about the flag.
fn event_result(flags: u16, code: i32) -> (u16, Status) {
    if code == 0 || code == i32::from(abi::CANCELLED) {
        return ((flags & !abi::CANCELLED) | code as u16, Status::OK);
    }
    if code > 0 {
        return (flags, Status::INVALID);
    }
    let code = code.unsigned_abs();
    let vetoed = u16::from(code & FAILED_CANCELLED != 0) * abi::CANCELLED;
    (flags | vetoed, failure((code & 0xFF) as i32))
}

fn engine() -> Result<&'static Engine, String> {
    if let Some(engine) = ENGINE.get() {
        return Ok(engine);
    }
    let mut config = Config::new();
    config
        .epoch_interruption(true)
        // 越界和栈溢出走运行时的信号陷阱，保留缺省的 Spectre 缓解：guest 不受信任，
        // 沙箱隔离比省下的一点检查更要紧。运行时的处理器只认自己代码里的故障，其余交回原处理。
        // Out-of-bounds accesses and stack overflows use the runtime's signal traps and keep
        // the default Spectre mitigations: guests are untrusted, so isolation matters more
        // than the checks saved. The runtime handles only faults in its own code and passes
        // the rest on.
        .max_wasm_stack(limits::WASM_STACK)
        .memory_reservation(16 << 20)
        .memory_reservation_for_growth(16 << 20);
    let engine = Engine::new(&config).map_err(|e| format!("{e:#}"))?;
    Ok(ENGINE.get_or_init(|| engine))
}

fn components(directory: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "wasm") && path.is_file())
        .collect();
    files.sort();
    files
}

/// 装载 `<插件目录>/plugins/*.wasm`。单个 guest 装不上只记日志，其余照常。
/// Load `<plugin dir>/plugins/*.wasm`; a guest that fails to load is logged and skipped.
pub(crate) unsafe extern "C" fn on_load(
    table: *const abi::HostTable,
    info: *const abi::LoadInfo,
) -> Status {
    if table.is_null() || info.is_null() {
        return Status::INVALID;
    }
    // 先读尺寸前缀，够大才借完整的记录。 / Read the size prefix before borrowing the record.
    if unsafe { table.cast::<u32>().read() } < size_of::<abi::HostTable>() as u32
        || unsafe { info.cast::<u32>().read() } < size_of::<abi::component::Bridge>() as u32
    {
        return Status::TOO_OLD;
    }
    let table = TABLE.get_or_init(|| unsafe { *table });
    if !abi::supports_minor(table.abi_minor, abi::ABI_MINOR) {
        return Status::TOO_OLD;
    }
    let Some(directory) = (unsafe { (*info).plugin_dir.as_str() }) else {
        return Status::INVALID;
    };
    let directory = Path::new(directory).join("plugins");
    let bridge = unsafe { &*info.cast::<abi::component::Bridge>() };
    CURRENT_COMPONENT.get_or_init(|| bridge.current);
    catch_unwind(AssertUnwindSafe(|| load(&directory, bridge))).unwrap_or(Status::PANICKED)
}

struct Pending<'a> {
    engine: &'a Engine,
    path: &'a Path,
    index: u32,
    result: Option<Result<Guest, String>>,
}

/// Called synchronously in the component's private registration frame.
unsafe extern "C" fn load_instance(data: *mut core::ffi::c_void) -> Status {
    let pending = unsafe { &mut *data.cast::<Pending<'_>>() };
    let loaded = catch_unwind(AssertUnwindSafe(|| {
        Guest::load(pending.engine, pending.index, pending.path)
    }))
    .unwrap_or_else(|_| Err("component load panicked".into()));
    let ok = loaded.is_ok();
    pending.result = Some(loaded);
    if ok { Status::OK } else { Status::REFUSED }
}

fn instance(index: u32) -> Option<&'static Guest> {
    current()?.guests.get(index as usize)?.as_ref()
}

extern "C" fn failed(index: u32) -> u8 {
    instance(index)
        .is_some_and(|guest| guest.shared.disabled())
        .into()
}

fn load(directory: &Path, bridge: &abi::component::Bridge) -> Status {
    if current().is_some() {
        log(abi::LOG_ERROR, "already loaded in this process");
        return Status::INVALID;
    }
    let engine = match engine() {
        Ok(engine) => engine,
        Err(reason) => {
            log(
                abi::LOG_ERROR,
                &format!("cannot start the runtime: {reason}"),
            );
            return Status::INVALID;
        }
    };
    let files = components(directory);
    if files.len() > limits::GUESTS {
        log(
            abi::LOG_ERROR,
            &format!(
                "{} guests exceed the limit of {}",
                files.len(),
                limits::GUESTS
            ),
        );
        return Status::INVALID;
    }
    if !files.is_empty() {
        clock::start(engine.clone(), activity);
    }
    *LOADING.lock() = Some(Loading {
        bindings: Vec::new(),
        commands: HashMap::new(),
        current: 0,
    });
    let mut guests = Vec::with_capacity(files.len());
    let mut failures = Vec::new();
    for (index, file) in files.iter().enumerate() {
        let kept = {
            let mut loading = LOADING.lock();
            let loading = loading.as_mut().expect("loading");
            loading.current = 0;
            loading.bindings.len()
        };
        let stem = file
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default();
        let mut pending = Pending {
            engine,
            path: file,
            index: index as u32,
            result: None,
        };
        let spec = abi::component::Instance {
            index: index as u32,
            load: load_instance,
            lifecycle,
            failed,
        };
        // 服务端不收这样的名字，而它只会答一个状态码，所以先在这里说清楚。
        // The server refuses such a name with nothing but a status, so say it here first.
        let result = if guest::valid_id(stem) {
            let status = unsafe {
                (bridge.register)(abi::Str::borrowed(stem), spec, (&raw mut pending).cast())
            };
            pending
                .result
                .unwrap_or_else(|| Err(format!("component registration returned {status}")))
        } else {
            Err("the file name must use lowercase letters, digits and underscores".into())
        };
        match result {
            Ok(guest) => {
                log(
                    abi::LOG_INFO,
                    &format!("loaded guest {} {}", guest.shared.id, guest.version),
                );
                guests.push(Some(guest));
            }
            Err(reason) => {
                let mut loading = LOADING.lock();
                let loading = loading.as_mut().expect("loading");
                loading.bindings.truncate(kept);
                loading.commands.retain(|_, owner| owner != stem);
                log(
                    abi::LOG_ERROR,
                    &format!("cannot load guest {}: {reason}", file.display()),
                );
                let id = file.file_stem().unwrap_or_default().to_string_lossy();
                failures.push(Failure {
                    id: id.into_owned(),
                    reason,
                });
                guests.push(None);
            }
        }
    }
    let loading = LOADING.lock().take().expect("loading");
    let host = Box::new(Host {
        guests: guests.into_boxed_slice(),
        bindings: loading.bindings.into_boxed_slice(),
        failures: failures.into_boxed_slice(),
    });
    HOST.store(Box::into_raw(host), Ordering::Release);
    Status::OK
}

fn registering<R>(
    shared: &Shared,
    count: usize,
    register: impl FnOnce(&mut Loading) -> Result<R, i32>,
) -> Result<R, i32> {
    let mut loading = LOADING.lock();
    let loading = loading.as_mut().ok_or(Status::NO_CONTEXT.0)?;
    if loading.current + count > limits::REGISTRATIONS {
        log(
            abi::LOG_WARN,
            &format!(
                "guest {}: more than {} registrations",
                shared.id,
                limits::REGISTRATIONS
            ),
        );
        return Err(Status::REFUSED.0);
    }
    let result = register(loading)?;
    loading.current += count;
    Ok(result)
}

fn status(status: Status) -> Result<(), i32> {
    match status {
        Status::OK => Ok(()),
        Status(code) => Err(code),
    }
}

/// 记一条登记，返回它的下标给 `register` 当 `user`；没登记成就不记。
/// Record one registration, handing its index to `register` as `user`; nothing stays on failure.
fn bind(shared: &Shared, user: u64, register: impl FnOnce(u64) -> Status) -> Result<(), i32> {
    registering(shared, 1, |loading| {
        status(register(loading.bindings.len() as u64))?;
        loading.bindings.push(Binding {
            guest: shared.index,
            user,
        });
        Ok(())
    })
}

/// 组件没有导出 `name`，登记了也叫不到。 / Without the export `name` nothing could be called.
fn lacks(shared: &Shared, name: &str) -> Result<(), i32> {
    log(
        abi::LOG_WARN,
        &format!(
            "guest {}: the component does not export `{name}`, so nothing was registered",
            shared.id
        ),
    );
    Err(Status::TOO_OLD.0)
}

fn exported(shared: &Shared, entry: Entry) -> Result<(), i32> {
    if shared.exports.has(entry) {
        Ok(())
    } else {
        lacks(shared, entry.name())
    }
}

/// 事件能不能监听：契约里有、组件也导出了。
/// Whether an event can be listened to: it is in the contract and the component exports it.
fn heard(shared: &Shared, kind: u16) -> Result<(), i32> {
    let name = event_name(kind).ok_or(Status::UNAVAILABLE.0)?;
    if shared.exports.hears(kind) {
        Ok(())
    } else {
        lacks(shared, name)
    }
}

/// 登记监听器。 / Register a listener.
pub(crate) fn listen(
    shared: &Shared,
    kind: u16,
    priority: u8,
    flags: u8,
    user: u64,
) -> Result<(), i32> {
    let listen = table()
        .and_then(|table| table.listen)
        .ok_or(Status::TOO_OLD.0)?;
    heard(shared, kind)?;
    bind(shared, user, |index| unsafe {
        listen(kind, priority, flags, Some(listener), index)
    })
}

/// 登记只听自己圈的区域里的监听器。 / Register a listener for this plugin's regions only.
pub(crate) fn listen_in(
    shared: &Shared,
    kind: u16,
    priority: u8,
    flags: u8,
    user: u64,
) -> Result<(), i32> {
    let listen = table()
        .and_then(|table| table.listen_in)
        .ok_or(Status::TOO_OLD.0)?;
    heard(shared, kind)?;
    bind(shared, user, |index| unsafe {
        listen(kind, priority, flags, Some(listener), index)
    })
}

/// 登记一个槽在合岛时怎么并。 / Register how one slot is combined when islands merge.
pub(crate) fn on_islands_merged(shared: &Shared, slot: u64, user: u64) -> Result<(), i32> {
    let register = table()
        .and_then(|table| table.on_islands_merged)
        .ok_or(Status::TOO_OLD.0)?;
    exported(shared, Entry::IslandsMerged)?;
    bind(shared, user, |index| unsafe {
        register(slot, Some(merge), index)
    })
}

/// 发布一个可以同步调用的服务，装载时和以后都行。
/// Publish a service others can call synchronously, during loading or later.
pub(crate) fn provide_call(
    shared: &Shared,
    name: &str,
    version: u32,
    user: u64,
) -> Result<(), i32> {
    let provide = table()
        .and_then(|table| table.provide_call)
        .ok_or(Status::TOO_OLD.0)?;
    exported(shared, Entry::ServiceCall)?;
    let publish =
        |index| unsafe { provide(abi::Str::borrowed(name), version, Some(service), index) };
    if current().is_none() {
        return bind(shared, user, publish);
    }
    let index = {
        let mut late = LATE.lock();
        let own = |binding: &Binding| binding.guest == shared.index;
        // 同一个数只占一项，反复发布不会越攒越多。
        // One entry per number, so publishing again and again does not pile up.
        let known = late.iter().position(|b| own(b) && b.user == user);
        match known {
            Some(index) => index,
            None if late.iter().filter(|b| own(b)).count() >= limits::REGISTRATIONS => {
                return Err(Status::REFUSED.0);
            }
            None => {
                late.push(Binding {
                    guest: shared.index,
                    user,
                });
                late.len() - 1
            }
        }
    };
    status(publish(index as u64 | LATE_BIT))
}

/// 根命令名先到先得：别的 guest 已经登记过的名字拒绝并警告。
/// Root command names are first come, first served; a name another guest holds is refused
/// with a warning.
fn claim(loading: &Loading, shared: &Shared, name: &str) -> Result<(), i32> {
    match loading.commands.get(name) {
        Some(owner) if *owner != shared.id => {
            log(
                abi::LOG_WARN,
                &format!(
                    "guest {}: command /{name} is already registered by guest {owner}",
                    shared.id
                ),
            );
            Err(Status::REFUSED.0)
        }
        _ => Ok(()),
    }
}

/// 登记带原文参数的根命令。 / Register a root command with a raw argument.
pub(crate) fn command(shared: &Shared, name: &str, level: u8, user: u64) -> Result<(), i32> {
    let register = table()
        .and_then(|table| table.command)
        .ok_or(Status::TOO_OLD.0)?;
    exported(shared, Entry::Command)?;
    registering(shared, 1, |loading| {
        claim(loading, shared, name)?;
        let index = loading.bindings.len() as u64;
        status(unsafe { register(abi::Str::borrowed(name), level, Some(raw_command), index) })?;
        loading.bindings.push(Binding {
            guest: shared.index,
            user,
        });
        loading.commands.insert(name.to_owned(), shared.id.clone());
        Ok(())
    })
}

/// 登记一棵命令树。 / Register one command tree.
pub(crate) fn command_tree(
    shared: &Shared,
    scope: u8,
    nodes: &[wit::CommandTreeNode],
    permissions: Option<&[String]>,
) -> Result<(), i32> {
    let register = table()
        .and_then(|table| table.command_tree)
        .ok_or(Status::TOO_OLD.0)?;
    if nodes.iter().any(|node| node.execute.is_some()) {
        exported(shared, Entry::ParsedCommand)?;
    }
    if nodes.iter().any(|node| node.suggest.is_some()) {
        exported(shared, Entry::Suggestion)?;
    }
    let callbacks = nodes
        .iter()
        .map(|node| usize::from(node.execute.is_some()) + usize::from(node.suggest.is_some()))
        .sum();
    registering(shared, callbacks, |loading| {
        if let Some(root) = nodes.first() {
            claim(loading, shared, &root.name)?;
        }
        let kept = loading.bindings.len();
        let mut bind = |user: Option<u64>| {
            user.map_or(0, |user| {
                loading.bindings.push(Binding {
                    guest: shared.index,
                    user,
                });
                (loading.bindings.len() - 1) as u64
            })
        };
        let native: Vec<abi::CommandTreeNode> = nodes
            .iter()
            .map(|node| abi::CommandTreeNode {
                parent: node.parent,
                name: abi::Str::borrowed(&node.name),
                kind: node.kind,
                level: node.level,
                flags: node.flags,
                min: node.min,
                max: node.max,
                execute: node.execute.map(|_| parsed_command as abi::ParsedCommandFn),
                suggest: node.suggest.map(|_| suggestion as abi::SuggestionFn),
                user: bind(node.execute),
                suggest_user: bind(node.suggest),
            })
            .collect();
        let result = if let Some(permissions) = permissions {
            let register = table()
                .and_then(|t| t.permission_tree)
                .ok_or(Status::TOO_OLD.0)?;
            let names: Vec<_> = permissions.iter().map(|s| abi::Str::borrowed(s)).collect();
            unsafe { register(scope, native.as_ptr(), names.as_ptr(), native.len()) }
        } else {
            unsafe { register(scope, native.as_ptr(), native.len()) }
        };
        if let Err(code) = status(result) {
            loading.bindings.truncate(kept);
            return Err(code);
        }
        if let Some(root) = nodes.first() {
            loading
                .commands
                .insert(root.name.clone(), shared.id.clone());
        }
        Ok(())
    })
}

/// 停用一个 guest：记日志，交回它的加载票、结构模板和离线存档。之后它的回调都被跳过。
/// Disable a guest: log it and hand back its chunk tickets, structures and offline saves; its
/// callbacks are skipped from now on.
fn fail(guest: &Guest, reason: &str) {
    if !guest.shared.disable(reason) {
        return;
    }
    log(
        abi::LOG_ERROR,
        &format!("guest {} disabled: {reason}", guest.shared.id),
    );
    release_held(guest);
}

/// 出错时给的状态码；0 说不清是什么，按约定外的值算。
/// The status of a failure; 0 names none and counts as a value outside the contract.
fn failure(code: i32) -> Status {
    match code.saturating_abs() {
        0 => Status::INVALID,
        code => Status(code),
    }
}

/// 和原生插件一样，回调返回 PANICKED 是主动要求停用。
/// As for native plugins, a callback returning PANICKED asks to be disabled.
fn heed(guest: &Guest, what: &str, status: Status) -> Status {
    if status == Status::PANICKED {
        fail(guest, &format!("{what} returned {status}"));
    }
    status
}

/// 实例出了错（越界、panic、超时）：连同它的内存丢掉，下一次调用用新的。一分钟里次数太多才停用
/// 整个 guest。
/// An instance went wrong (a trap, a panic, a timeout): drop it with its memory and let the next
/// call use a new one. Too many within a minute disable the whole guest.
fn fault(guest: &Guest, lease: Option<Lease<'_>>, reason: &str) {
    if let Some(instance) = lease.and_then(Lease::discard) {
        // 只有它知道的句柄，没人还得了，宿主替它还。还在它的回调里，身份是对的。
        // Nobody else can give back the handles only it knew, so the host does, still inside the
        // component's callback and thus under its name.
        guest.shared.structures.lost(instance);
        guest.shared.saves.lost(instance);
        give_back(&guest.shared);
    }
    let times = guest.shared.fault();
    if times > limits::FAULTS {
        fail(
            guest,
            &format!("{times} faults within a minute, the last one: {reason}"),
        );
        return;
    }
    let lost = match guest.instances {
        guest::Instances::Single => {
            "; everything it kept in memory is gone, and the new one runs `load` but not `enable`"
        }
        guest::Instances::Pooled => " with its memory",
    };
    log(
        abi::LOG_ERROR,
        &format!(
            "guest {}: {reason}. The instance was discarded{lost} ({times} of {} faults \
             allowed per minute)",
            guest.shared.id,
            limits::FAULTS
        ),
    );
}

/// 主人没了的句柄都还掉。这时还不了的（这次回调已经被放弃，或者在没有世界的线程上）记着，下次叫到
/// 这个组件时再试。
/// Give back every handle whose holder is gone. What cannot be now, because the server gave up on
/// this callback or the thread has no world, stays noted and is tried again at the component's next
/// callback.
#[cold]
fn give_back(shared: &Shared) {
    // 先清再看：别的线程这时又欠下的不会被盖掉。
    // Clear before looking, so what another thread adds meanwhile is not overwritten.
    shared.owing.store(false, Ordering::SeqCst);
    let (structures, saves) = (shared.structures.strays(), shared.saves.strays());
    let owed = structures.len() + saves.len();
    let done = free_structures(shared, structures) + close_saves(shared, saves);
    if done < owed {
        shared.owing.store(true, Ordering::Relaxed);
    }
}

/// 还掉几份模板，返回还成了几份。 / Free structures and return how many went through.
fn free_structures(shared: &Shared, structures: Vec<u64>) -> usize {
    let Some(free) = table().and_then(|table| table.free_structure) else {
        return 0;
    };
    let gone = |&structure: &u64| {
        let status = unsafe { free(structure) };
        matches!(status, Status::OK | Status::NOT_FOUND)
    };
    let gone = structures.into_iter().filter(gone);
    gone.map(|structure| shared.structures.freed(0, structure))
        .count()
}

/// 关掉几份离线存档，改过的都存，返回关成了几份。
/// Close offline saves, keeping what was changed, and return how many went through.
fn close_saves(shared: &Shared, saves: Vec<u64>) -> usize {
    let Some(close) = table().and_then(|table| table.close_player) else {
        return 0;
    };
    let gone = |&save: &u64| {
        let status = unsafe { close(save, 1) };
        matches!(status, Status::OK | Status::NOT_FOUND)
    };
    let gone = saves.into_iter().filter(gone);
    gone.map(|save| shared.saves.freed(0, save)).count()
}

/// 交回加载票、结构模板和离线存档。 / Hand back chunk tickets, structures and offline saves.
fn release_held(guest: &Guest) {
    free_structures(&guest.shared, guest.shared.structures.all());
    close_saves(&guest.shared, guest.shared.saves.all());
    let tickets = std::mem::take(&mut *guest.shared.tickets.lock());
    if let Some(release) = table().and_then(|table| table.release_chunk_ticket) {
        for (ticket, _) in tickets.into_iter().filter(|(_, persist)| !persist) {
            // 当前线程交不回的票留给原生宿主在停用 `wasm_host` 时回收。
            // Tickets this thread cannot release are reclaimed when `wasm_host` stops.
            unsafe { release(ticket) };
        }
    }
}

/// 借一个实例；借不到时按原因记日志或停用 guest。
/// Borrow an instance, logging or disabling the guest when that fails.
fn lease(guest: &'static Guest) -> Option<Lease<'static>> {
    lease_within(guest, Wait::Call)
}

/// 同 [`lease`]，按 `wait` 等。 / As [`lease`], waiting as `wait` says.
fn lease_within(guest: &'static Guest, wait: Wait) -> Option<Lease<'static>> {
    if guest.shared.disabled() {
        return None;
    }
    if guest.shared.owing.load(Ordering::Relaxed) {
        give_back(&guest.shared);
    }
    let engine = ENGINE.get()?;
    match guest.acquire(engine, wait) {
        Ok(lease) => Some(lease),
        Err(Skip::Busy) => {
            if guest.shared.due(Warning::Busy) {
                let stats = guest.stats();
                log(
                    abi::LOG_WARN,
                    &format!(
                        "guest {}: no instance became free within {} ms, callback skipped \
                         ({} skipped so far)",
                        guest.shared.id,
                        wait.limit().as_millis(),
                        stats.timeouts
                    ),
                );
            }
            None
        }
        Err(Skip::Nested) => {
            if guest.shared.due(Warning::Nested) {
                let stats = guest.stats();
                log(
                    abi::LOG_DEBUG,
                    &format!(
                        "guest {}: no free instance for a nested callback, skipped \
                         ({} skipped so far)",
                        guest.shared.id, stats.nested_skips
                    ),
                );
            }
            None
        }
        Err(Skip::Failed(reason)) => {
            fault(guest, None, &format!("a new instance {reason}"));
            None
        }
    }
}

/// 在借到的实例上跑一个返回状态码的导出。它返回的错误只算这一次没做成；trap 和超时丢掉这个
/// 实例，见 [`fault`]。
/// Run a status-returning export on a borrowed instance. An error it returns only fails this
/// call; a trap or a timeout discards the instance, see [`fault`].
fn run(
    guest: &'static Guest,
    what: &str,
    budget_ms: u64,
    call: impl FnOnce(&Exports, &mut Store<State>) -> wasmtime::Result<i32>,
) -> Status {
    let Some(mut lease) = lease(guest) else {
        return Status::OK;
    };
    let result = guest::call(lease.instance(), budget_ms, call);
    finish(guest, lease, what, result)
}

/// 一次调用完了，看它的结果。 / A call is over; act on its result.
fn finish(guest: &Guest, lease: Lease<'_>, what: &str, result: Result<i32, String>) -> Status {
    match result {
        Ok(code) => heed(guest, what, Status(code.unsigned_abs() as i32)),
        Err(reason) => {
            fault(guest, Some(lease), &format!("{what} {reason}"));
            Status::REFUSED
        }
    }
}

/// 同 [`run`]，要的是一段文本；借不到实例时返回 `BUSY`，对方可以稍后再问。
/// As [`run`] for an answer in text; without a free instance it is `BUSY` and worth asking later.
fn ask(
    guest: &'static Guest,
    what: &str,
    call: impl FnOnce(&Exports, &mut Store<State>) -> wasmtime::Result<Result<String, i32>>,
) -> Result<String, Status> {
    let Some(mut lease) = lease(guest) else {
        return Err(if guest.shared.disabled() {
            Status::UNAVAILABLE
        } else {
            Status::BUSY
        });
    };
    match guest::call(lease.instance(), limits::CALL_BUDGET_MS, call) {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(code)) => Err(heed(guest, what, failure(code))),
        Err(reason) => {
            fault(guest, Some(lease), &format!("{what} {reason}"));
            Err(Status::REFUSED)
        }
    }
}

fn bound(user: u64) -> Option<(&'static Guest, u64)> {
    let host = current()?;
    let binding = if user & LATE_BIT == 0 {
        *host.bindings.get(usize::try_from(user).ok()?)?
    } else {
        *LATE.lock().get(usize::try_from(user ^ LATE_BIT).ok()?)?
    };
    let guest = host.guests.get(binding.guest as usize)?.as_ref()?;
    Some((guest, binding.user))
}

pub(crate) unsafe extern "C" fn on_enable() -> Status {
    Status::OK
}

unsafe extern "C" fn lifecycle(index: u32, enabled: u8) -> Status {
    answered("component lifecycle", || {
        let Some(guest) = instance(index) else {
            return Status::OK;
        };
        if enabled != 0 {
            let status = run(
                guest,
                "enable",
                limits::LIFECYCLE_BUDGET_MS,
                |exports, store| exports.call_enable(store),
            );
            if status != Status::OK {
                fail(guest, &format!("enable returned {status}"));
            }
            status
        } else {
            let status = run(
                guest,
                "disable",
                limits::LIFECYCLE_BUDGET_MS,
                |exports, store| exports.call_disable(store),
            );
            release_held(guest);
            if crate::restart::requested(&guest.state_path)
                && let Some(mut guard) = lease(guest)
            {
                let instance = guard.instance();
                instance.store.data_mut().phase = crate::state::Phase::Manifest;
                let result =
                    guest::call(instance, limits::LIFECYCLE_BUDGET_MS, |exports, store| {
                        exports.call_save_dev_state(store)
                    })
                    .and_then(|bytes| crate::restart::write(&guest.state_path, &bytes));
                instance.store.data_mut().phase = crate::state::Phase::Run;
                if let Err(reason) = result {
                    log(abi::LOG_WARN, &format!("{}: {reason}", guest.shared.id));
                }
            }
            guest.shared.store.flush();
            status
        }
    })
}

pub(crate) unsafe extern "C" fn on_disable() -> Status {
    guarded("on_disable", || {
        let host = HOST.swap(std::ptr::null_mut(), Ordering::AcqRel);
        // 结构本身留着不释放：别的线程上晚到的回调可能还拿着它。
        // The record itself stays allocated: a late callback elsewhere may still hold it.
        if let Some(host) = unsafe { host.as_ref() } {
            for guest in host.guests.iter().flatten() {
                guest.clear();
                // 出错停用的不走上面的 `disable`。 / One disabled by a fault skips `disable` above.
                guest.shared.store.flush();
            }
        }
        LATE.lock().clear();
    })
}

/// The native dispatcher observes a failed child's status and drops its staged edits.
unsafe extern "C" fn listener(event: *mut abi::EventHeader, user: u64) -> Status {
    answered("an event listener", || {
        if event.is_null() {
            return Status::OK;
        }
        let (kind, flags) = unsafe { ((*event).kind, (*event).flags) };
        // 别的事件跳过就是保持原样；登录检查没做却说成功，被封的人就进来了。
        // Skipping other events leaves them as they were. A login check reported as done
        // without having run would let banned players in.
        let (wait, skipped) = if matches!(kind, abi::PRE_LOGIN | abi::LOGIN_VERDICT) {
            (Wait::Login, Status::REFUSED)
        } else {
            (Wait::Event, Status::OK)
        };
        let Some((guest, user)) = bound(user) else {
            return skipped;
        };
        let Some(mut lease) = lease_within(guest, wait) else {
            return skipped;
        };
        let instance = lease.instance();
        instance.store.data_mut().edits = Edits::default();
        // The reply writer is a host-only capability scoped to this invocation.
        let size = unsafe { (*event).size } as usize;
        instance.store.data_mut().reply = match kind {
            abi::PRE_LOGIN if size >= size_of::<abi::PreLogin>() => unsafe {
                (*event.cast::<abi::PreLogin>()).reply
            },
            abi::LOGIN_VERDICT if size >= size_of::<abi::LoginVerdict>() => unsafe {
                (*event.cast::<abi::LoginVerdict>()).reply
            },
            abi::SERVER_LIST_PING if size >= size_of::<abi::ServerListPing>() => unsafe {
                (*event.cast::<abi::ServerListPing>()).reply
            },
            _ => None,
        };
        let result = guest::call(instance, limits::CALL_BUDGET_MS, |exports, store| {
            unsafe { convert::call(exports, store, event, user) }
                .unwrap_or(Ok(i32::from(flags & abi::CANCELLED)))
        });
        instance.store.data_mut().reply = None;
        let edits = std::mem::take(&mut instance.store.data_mut().edits);
        let status = match result {
            Ok(code) => {
                let (flags, status) = event_result(flags, code);
                unsafe { (*event).flags = flags };
                // 名字要找，平时用不着。 / The name takes a search nobody needs otherwise.
                if status == Status::PANICKED {
                    heed(guest, event_name(kind).unwrap_or_default(), status);
                }
                status
            }
            Err(reason) => {
                let name = event_name(kind).unwrap_or_default();
                fault(guest, Some(lease), &format!("{name} {reason}"));
                Status::REFUSED
            }
        };
        settle(edits, status == Status::OK);
        status
    })
}

/// 提交或撤回一个监听器的事件修改。 / Commit or undo one listener's event edits.
fn settle(edits: Edits, commit: bool) {
    let Some(table) = table() else {
        return;
    };
    if commit {
        if let (Some(cells), Some(write)) = (edits.blocks, table.set_event_blocks) {
            unsafe { write(cells.as_ptr(), cells.len() as u32) };
        }
        return;
    }
    if let (Some(amount), Some(write)) = (edits.amount, table.set_event_amount) {
        unsafe { write(amount) };
    }
    if let (Some(items), Some(write)) = (edits.items, table.set_event_items) {
        unsafe { write(items.as_ptr(), items.len() as u32) };
    }
}

unsafe extern "C" fn raw_command(sender: abi::Handle, arguments: abi::Str, user: u64) -> Status {
    answered("a command", || {
        let Some((guest, user)) = bound(user) else {
            return Status::OK;
        };
        let Some(arguments) = (unsafe { arguments.as_str() }) else {
            return Status::OK;
        };
        run(
            guest,
            "on-command",
            limits::CALL_BUDGET_MS,
            |exports, store| exports.call_on_command(store, sender, arguments, user),
        )
    })
}

unsafe fn view<'a, T>(ptr: *const T, len: usize) -> &'a [T] {
    if ptr.is_null() || len == 0 || len > isize::MAX as usize / size_of::<T>().max(1) {
        return &[];
    }
    unsafe { core::slice::from_raw_parts(ptr, len) }
}

fn text(text: abi::Str) -> String {
    unsafe { text.as_str() }.unwrap_or_default().to_owned()
}

unsafe fn arguments(arguments: abi::CommandArguments) -> Vec<wit::CommandArgument> {
    unsafe { view(arguments.ptr, arguments.len) }
        .iter()
        .map(|argument| wit::CommandArgument {
            name: text(argument.name),
            kind: argument.kind,
            integer: argument.integer,
            number: argument.number,
            text: text(argument.text),
            location: wit::Location {
                dimension: argument.location.dimension,
                x: argument.location.x,
                y: argument.location.y,
                z: argument.location.z,
            },
            targets: unsafe { view(argument.targets, argument.target_count) }
                .iter()
                .map(|target| wit::CommandTarget {
                    handle: target.handle,
                    dimension: target.dimension,
                    flags: target.flags,
                })
                .collect(),
        })
        .collect()
}

unsafe extern "C" fn parsed_command(
    sender: abi::Handle,
    parsed: abi::CommandArguments,
    user: u64,
) -> Status {
    answered("a command", || {
        let Some((guest, user)) = bound(user) else {
            return Status::OK;
        };
        let parsed = unsafe { arguments(parsed) };
        run(
            guest,
            "on-parsed-command",
            limits::CALL_BUDGET_MS,
            |exports, store| exports.call_on_parsed_command(store, sender, &parsed, user),
        )
    })
}

unsafe extern "C" fn suggestion(
    request: *const abi::SuggestionRequest,
    add: abi::SuggestionAddFn,
    output: *mut u8,
    user: u64,
) -> Status {
    answered("a suggestion", || {
        let Some((guest, user)) = bound(user) else {
            return Status::OK;
        };
        let Some(request) = (unsafe { request.as_ref() }) else {
            return Status::OK;
        };
        let request = wit::SuggestionRequest {
            player: text(request.player),
            uuid: wit::Uuid {
                high: request.uuid.high,
                low: request.uuid.low,
            },
            level: request.level,
            input: text(request.input),
            cursor: request.cursor,
            remaining: text(request.remaining),
            arguments: unsafe { arguments(request.arguments) },
        };
        let Some(mut lease) = lease(guest) else {
            return Status::OK;
        };
        let instance = lease.instance();
        instance.store.data_mut().suggest = Some(SuggestOut { add, output });
        let result = guest::call(instance, limits::CALL_BUDGET_MS, |exports, store| {
            exports.call_on_suggestion(store, &request, user)
        });
        instance.store.data_mut().suggest = None;
        match result {
            Ok(code) => heed(guest, "on-suggestion", Status(code.unsigned_abs() as i32)),
            Err(reason) => {
                fault(guest, Some(lease), &format!("on-suggestion {reason}"));
                Status::REFUSED
            }
        }
    })
}

fn scheduled(token: u64, retired: bool) -> Option<(&'static Guest, u64)> {
    let guest = current()?.guests.get(token_guest(token))?.as_ref()?;
    let user = guest.shared.tasks.lock().deliver(token, retired)?;
    Some((guest, user))
}

/// 到期的任务。 / A due task.
pub(crate) unsafe extern "C" fn task(player: abi::Handle, token: u64) -> Status {
    answered("a task", || {
        let Some((guest, user)) = scheduled(token, false) else {
            return Status::OK;
        };
        let status = run(
            guest,
            "on-task",
            limits::CALL_BUDGET_MS,
            |exports, store| exports.call_on_task(store, player, user),
        );
        if guest.shared.disabled() {
            let mut tasks = guest.shared.tasks.lock();
            if let Some(id) = tasks.timer(token)
                && let Some(cancel) = table().and_then(|t| t.cancel_task)
            {
                unsafe { cancel(id, &mut 0) };
                tasks.take(token);
            }
        }
        status
    })
}

/// `open_player` 打开了。存档从这里起记在接到它的实例名下；没有实例接，就当场关掉。
/// `open_player` succeeded. From here on the save is noted under the instance that receives it, and
/// closed on the spot when none does.
pub(crate) unsafe extern "C" fn opened(save: abi::Handle, token: u64) -> Status {
    answered("an opened save", || {
        let Some((guest, user)) = scheduled(token, false) else {
            return Status::OK;
        };
        let Some(mut lease) = lease(guest) else {
            close_saves(&guest.shared, vec![save]);
            return Status::OK;
        };
        let instance = lease.instance();
        guest.shared.saves.gained(instance.store.data().id, save);
        let result = guest::call(instance, limits::CALL_BUDGET_MS, |exports, store| {
            exports.call_on_task(store, save, user)
        });
        finish(guest, lease, "on-task", result)
    })
}

/// 读到的一块，在后台线程上。副本只借到本次调用结束，所以整份抄给组件。
/// A chunk that was read, on a background thread. It is lent for this call only, so the component
/// gets a full copy.
pub(crate) unsafe extern "C" fn chunk(view: *const abi::ChunkView, token: u64) -> Status {
    answered("a chunk", || {
        let Some((guest, user)) = scheduled(token, false) else {
            return Status::OK;
        };
        // 这条线程不占世界，等得起；跳过了它就再也不来了。
        // This thread holds no world and can wait, and a skipped chunk does not come again.
        let Some(mut lease) = lease_within(guest, Wait::Login) else {
            return Status::OK;
        };
        let copy = unsafe { view.as_ref() }.map(|view| unsafe { copied(guest, view) });
        let result = guest::call(
            lease.instance(),
            limits::CHUNK_BUDGET_MS,
            |exports, store| exports.call_on_chunk(store, copy, user),
        );
        finish(guest, lease, "on-chunk", result)
    })
}

/// 抄一份给组件。方块最多几 MiB，方块实体没有上限，超过 [`limits::CHUNK_NBT_BYTES`] 的部分不抄。
/// A copy for the component. Blocks take a few MiB at most; block entities have no bound, so what
/// exceeds [`limits::CHUNK_NBT_BYTES`] is left out.
unsafe fn copied(guest: &Guest, chunk: &abi::ChunkView) -> wit::ChunkCopy {
    let mut room = limits::CHUNK_NBT_BYTES;
    let mut left_out = 0;
    let block_entities = unsafe { view(chunk.block_entities, chunk.block_entity_count as usize) }
        .iter()
        .map(|entity| {
            let nbt = unsafe { entity.nbt.as_slice() }.unwrap_or_default();
            let fits = room.checked_sub(nbt.len());
            room = fits.unwrap_or(room);
            left_out += usize::from(fits.is_none());
            wit::BlockEntityCopy {
                pos: convert::pos(entity.pos),
                kind: entity.kind,
                nbt: fits.map(|_| nbt.to_vec()),
            }
        })
        .collect();
    if left_out > 0 && guest.shared.due(Warning::Chunk) {
        log(
            abi::LOG_WARN,
            &format!(
                "guest {}: chunk {} {} holds over {} MiB of block entity data, {left_out} of them \
                 were handed over without it",
                guest.shared.id,
                chunk.x,
                chunk.z,
                limits::CHUNK_NBT_BYTES >> 20
            ),
        );
    }
    let maps = if chunk.heightmaps.is_null() { 0 } else { 1024 };
    wit::ChunkCopy {
        x: chunk.x,
        z: chunk.z,
        min_section: chunk.min_section,
        sections: unsafe { view(chunk.sections, chunk.section_count as usize) }
            .iter()
            .map(|section| wit::SectionCopy {
                palette: unsafe { view(section.palette, section.palette_count as usize) }.to_vec(),
                bits: section.bits,
                data: unsafe { view(section.data, section.data_count as usize) }.to_vec(),
            })
            .collect(),
        heightmaps: unsafe { view(chunk.heightmaps, maps) }.to_vec(),
        block_entities,
        entity_count: chunk.entity_count,
    }
}

/// 目标已经消失的任务。 / A task whose target is gone.
pub(crate) unsafe extern "C" fn retired(_: abi::Handle, token: u64) -> Status {
    answered("a retired task", || {
        scheduled(token, true).map_or(Status::OK, |(guest, user)| {
            run(
                guest,
                "on-retired",
                limits::CALL_BUDGET_MS,
                |exports, store| exports.call_on_retired(store, user),
            )
        })
    })
}

// Goal user IDs are part of the public goal key, not one-shot task tokens.
// Resolve the component from the active native callback, never from guest-provided data.
pub(crate) unsafe extern "C" fn goal(entity: u64, user: u64) -> Status {
    answered("AI goal", || {
        let guest = CURRENT_COMPONENT.get().and_then(|read| instance(read()));
        guest.map_or(Status::OK, |guest| {
            run(
                guest,
                "on-task",
                limits::CALL_BUDGET_MS,
                |exports, store| exports.call_on_task(store, entity, user),
            )
        })
    })
}

pub(crate) fn permission_provider(shared: &Shared, user: u64) -> Result<(), i32> {
    let register = table()
        .and_then(|t| t.permission_provider)
        .ok_or(Status::TOO_OLD.0)?;
    exported(shared, Entry::PermissionCheck)?;
    bind(shared, user, |index| unsafe {
        register(Some(permission), index)
    })
}

unsafe extern "C" fn merge(
    slot: u64,
    kept: abi::Str,
    dropped: abi::Str,
    out: *mut abi::TextBuffer,
    user: u64,
) -> Status {
    answered("a merge of islands", || {
        let (Some((guest, user)), Some(out)) = (bound(user), unsafe { out.as_mut() }) else {
            return Status::INVALID;
        };
        let (kept, dropped) = (text(kept), text(dropped));
        let combined = ask(guest, "on-islands-merged", |exports, store| {
            exports.call_on_islands_merged(store, slot, &kept, &dropped, user)
        });
        match combined {
            Ok(text) => {
                out.len = text.len();
                if text.len() > out.capacity {
                    return Status::TOO_SMALL;
                }
                unsafe { core::ptr::copy_nonoverlapping(text.as_ptr(), out.ptr, text.len()) };
                Status::OK
            }
            Err(status) => status,
        }
    })
}

unsafe extern "C" fn service(
    caller: abi::Str,
    request: abi::Str,
    answer: abi::ServiceAnswerFn,
    output: *mut u8,
    user: u64,
) -> Status {
    answered("a service call", || {
        let Some((guest, user)) = bound(user) else {
            return Status::UNAVAILABLE;
        };
        let (caller, request) = (text(caller), text(request));
        let reply = ask(guest, "on-service-call", |exports, store| {
            exports.call_on_service_call(store, &caller, &request, user)
        });
        match reply {
            Ok(text) => unsafe { answer(output, abi::Str::borrowed(&text)) },
            Err(status) => status,
        }
    })
}

unsafe extern "C" fn permission(
    subject: *const abi::PermissionSubject,
    node: abi::Str,
    user: u64,
    out: *mut u8,
) -> Status {
    if subject.is_null() || out.is_null() {
        return Status::INVALID;
    }
    // 叫不进去和原生的提供者停用了一样，算没有意见，由节点的缺省等级定。
    // A provider that cannot be entered has no opinion, as a disabled native one, and the node's
    // default level decides.
    unsafe { out.write(abi::PERMISSION_DEFAULT) };
    answered("permission check", || {
        let Some((guest, user)) = bound(user) else {
            return Status::OK;
        };
        let node = text(node);
        // 1.4 以前的提供者答不出「没有意见」，没见过的节点一律答否。拿原版命令去问，就把它们全关了。
        // Providers older than 1.4 cannot abstain and deny nodes they never heard of, which would
        // switch every vanilla command off.
        if guest.minor < 4 && node.starts_with("minecraft.command.") {
            return Status::OK;
        }
        // 每个玩家的每个节点都可能问一次，和事件一样多。
        // It may be asked for every node of every player, as often as events.
        let Some(mut lease) = lease_within(guest, Wait::Event) else {
            return Status::OK;
        };
        let subject = unsafe { &*subject };
        let query = wit::PermissionSubjectV2 {
            player: subject.player,
            uuid: convert::uuid(subject.uuid),
            name: text(subject.name),
            level: subject.level,
            dimension: subject.dimension,
        };
        match guest::call(
            lease.instance(),
            limits::CALL_BUDGET_MS,
            |exports, store| exports.call_permission_check(store, query, &node, user),
        ) {
            Ok(value @ 0..=2) => {
                unsafe { out.write(value as u8) };
                Status::OK
            }
            Ok(value) => heed(
                guest,
                "permission-check",
                Status(value.unsigned_abs() as i32),
            ),
            Err(reason) => {
                fault(guest, Some(lease), &format!("permission-check {reason}"));
                Status::REFUSED
            }
        }
    })
}

pub(crate) fn declaration(
    shared: &Shared,
    entry: Option<unsafe extern "C" fn(abi::Str) -> Status>,
    name: &str,
) -> Result<(), i32> {
    let register = entry.ok_or(Status::TOO_OLD.0)?;
    registering(shared, 1, |_| {
        status(unsafe { register(abi::Str::borrowed(name)) })
    })
}

pub(crate) fn permission_node(shared: &Shared, node: &str, level: u8) -> Result<(), i32> {
    let register = table()
        .and_then(|t| t.permission_node)
        .ok_or(Status::TOO_OLD.0)?;
    registering(shared, 1, |_| {
        status(unsafe { register(abi::Str::borrowed(node), level) })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_listener_adds_a_veto_but_never_lifts_one() {
        const VETOED: u16 = abi::CANCELLED;
        assert_eq!(event_result(VETOED, 0), (0, Status::OK));
        assert_eq!(event_result(0, 1), (VETOED, Status::OK));
        assert_eq!(event_result(0, -0x100), (VETOED, Status::INVALID));
        assert_eq!(event_result(VETOED, 0x8001), (VETOED, Status::INVALID));
        // 已发布的 SDK 出错只返回取负的状态码。 / Released SDKs return just the negated status.
        for flags in [0, VETOED] {
            assert_eq!(event_result(flags, -5), (flags, Status(5)));
            assert_eq!(event_result(flags, -(5 | 0x100)), (VETOED, Status(5)));
        }
    }
}
