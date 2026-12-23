//! 一个 guest：编译好的组件、它的实例池和取实例的规则。
//! One guest: its compiled component, instance pool and the rules for borrowing an instance.
use crate::{
    clock,
    exports::{Exports, Forms, Index},
    limits,
    state::{Meter, Phase, Shared, State},
    wasi, wit,
};
use mc_bamboo_plugin_abi::Status;
use parking_lot::{Mutex, MutexGuard};
use serde::Deserialize;
use std::{
    cell::Cell,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use wasmtime::{
    Engine, Store, Trap, WasmBacktrace,
    component::{Component, HasSelf, InstancePre, Linker},
};

/// 一个实例：自己的线性内存和宿主状态。 / One instance with its own memory and host state.
pub(crate) struct Instance {
    pub store: Store<State>,
    pub exports: Exports,
}

/// 池里的一个位置。按缓存行对齐，各线程主要只碰自己的那一个。
/// One pool position, cache-line aligned since each thread mostly touches its own.
#[repr(align(128))]
#[derive(Default)]
pub(crate) struct Slot {
    instance: Mutex<Option<Box<Instance>>>,
    running: AtomicBool,
    calls: AtomicU64,
    other_slot: AtomicU64,
    waited: AtomicU64,
    wait_nanos: AtomicU64,
    wait_max: AtomicU64,
    timeouts: AtomicU64,
    nested_skips: AtomicU64,
    /// 有事件等满时限也没等到的是第几次借用。 / The borrow, by number, that an event waited out in vain.
    given_up: AtomicU64,
}

/// 实例都忙时等多久。 / How long to wait while every instance is busy.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wait {
    /// 事件：最多 [`limits::ACQUIRE_WAIT`]。同一次借用只白等一回：占着实例的那次卡在很久的宿主调用里
    /// 时，一刻里的上百个事件不能各等一遍，把别的岛也拖住。
    /// Events: up to [`limits::ACQUIRE_WAIT`], and only once in vain per borrow. While the occupant is
    /// inside a long host call, a hundred events of one tick must not each wait and stall this island
    /// too.
    Event,
    /// 命令、任务、服务：最多 [`limits::ACQUIRE_WAIT`]，每次都等。它们少，跳过了也不会再来。
    /// Commands, tasks and services: up to [`limits::ACQUIRE_WAIT`] every time. There are few and a
    /// skipped one does not come again.
    Call,
    /// 登录检查和读来的区块，都不占世界的线程：最多 [`limits::LOGIN_WAIT`]，一次只放一个去等实例，其余的在后面排队，各岛的回调最多
    /// 和一个这样的抢。
    /// Login checks and chunks that were read, neither of which holds a world thread: up to
    /// [`limits::LOGIN_WAIT`], sending one at a time to wait for an instance with
    /// the rest queued behind it, so island callbacks compete with at most one of them.
    Login,
}

impl Wait {
    pub(crate) fn limit(self) -> Duration {
        match self {
            Self::Event | Self::Call => limits::ACQUIRE_WAIT,
            Self::Login => limits::LOGIN_WAIT,
        }
    }
}

/// 取实例的累计数字。 / Totals of instance borrowing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PoolStats {
    /// 池的大小。 / Pool size.
    pub slots: usize,
    /// 已经创建的实例数。 / Instances created so far.
    pub live: usize,
    /// 借到实例的次数。 / Successful borrows.
    pub calls: u64,
    /// 其中没借到本线程固定的位置、借了别的空位的次数。 / Borrows served by another free slot.
    pub other_slot: u64,
    /// 其中等过的次数。 / Borrows that had to wait.
    pub waited: u64,
    /// 等待的总纳秒数。 / Total nanoseconds waited.
    pub wait_nanos: u64,
    /// 单次等待的最大纳秒数。 / Longest single wait in nanoseconds.
    pub wait_max_nanos: u64,
    /// 等满时限仍没借到、跳过的顶层回调数。 / Top-level callbacks skipped after the full wait.
    pub timeouts: u64,
    /// 没有空闲实例而跳过的嵌套回调数。 / Nested callbacks skipped for lack of a free instance.
    pub nested_skips: u64,
}

thread_local! {
    static HOME: Cell<usize> = const { Cell::new(usize::MAX) };
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}
static NEXT_HOME: AtomicUsize = AtomicUsize::new(0);
/// 池外正在跑的生命周期调用数，让时钟保持清醒。 / Lifecycle calls outside pools, keeping the clock awake.
static BUSY: AtomicUsize = AtomicUsize::new(0);

/// 是否有不在池里的调用正在跑。 / Whether a call outside the pools is running.
pub(crate) fn busy() -> bool {
    BUSY.load(Ordering::SeqCst) > 0
}

fn home() -> usize {
    HOME.with(|home| {
        if home.get() == usize::MAX {
            home.set(NEXT_HOME.fetch_add(1, Ordering::Relaxed));
        }
        home.get()
    })
}

/// 清单，guest 的 `manifest` 导出返回的 TOML。 / The manifest returned by a guest's `manifest` export.
#[derive(Debug, Deserialize)]
pub(crate) struct Manifest {
    pub id: String,
    pub version: String,
    pub abi: String,
    #[serde(default)]
    pub instances: Instances,
}

/// 实例的组织方式。 / How instances are arranged.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Instances {
    /// 每个线程尽量用自己的实例。 / Threads use their own instance where possible.
    #[default]
    Pooled,
    /// 只有一个实例。 / Exactly one instance.
    Single,
}

/// 组件契约的次版本。 / Minor version of the component contract.
const WIT_MINOR: u16 = 4;

impl Manifest {
    /// 解析并核对清单。`stem` 是 `.wasm` 的文件名。
    /// Parse and check a manifest; `stem` is the `.wasm` file name.
    pub(crate) fn parse(text: &str, stem: &str) -> Result<Self, String> {
        let manifest: Self = toml::from_str(text).map_err(|e| format!("invalid manifest: {e}"))?;
        if manifest.id != stem {
            return Err(format!(
                "manifest id {:?} does not match the file name {stem:?}",
                manifest.id
            ));
        }
        if manifest.version.is_empty() || manifest.version.len() > 64 {
            return Err("manifest version must be 1 to 64 bytes".into());
        }
        if manifest.minor().is_none() {
            return Err(format!(
                "manifest abi {:?} is not supported by contract 1.{WIT_MINOR}",
                manifest.abi
            ));
        }
        Ok(manifest)
    }

    /// 清单里写的次版本，不支持的是 `None`。 / The minor version named, `None` when unsupported.
    fn minor(&self) -> Option<u16> {
        let (major, minor) = self.abi.split_once('.')?;
        let (major, minor) = (major.parse::<u16>().ok()?, minor.parse::<u16>().ok()?);
        (major == 1 && minor <= WIT_MINOR).then_some(minor)
    }
}

/// guest 的 id：小写字母、数字和下划线。 / Guest ids use lowercase letters, digits and underscores.
pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
}

/// 一个装好的 guest。 / A loaded guest.
pub(crate) struct Guest {
    pub shared: Arc<Shared>,
    pub state_path: std::path::PathBuf,
    pub version: String,
    pub instances: Instances,
    /// 它按哪个次版本的契约写的。 / Minor version of the contract it was written for.
    pub minor: u16,
    config: String,
    pre: InstancePre<State>,
    forms: Arc<Forms>,
    slots: Box<[Slot]>,
    /// 等得久的调用在这里排队。 / Where calls with a long wait queue.
    patient: Mutex<()>,
}

/// 缺省的池大小：逻辑核数加一（各岛线程加主控）。
/// Default pool size: logical cores plus one, for the island threads and the coordinator.
fn pool_size() -> usize {
    std::thread::available_parallelism().map_or(2, |n| n.get() + 1)
}

/// 出错的原因和组件里的函数名，最里面的在前。
/// What went wrong and in which functions of the component, innermost first.
fn describe(error: &wasmtime::Error, budget_ms: u64, meter: &Meter) -> String {
    let trap = error.downcast_ref::<Trap>();
    let mut reason = match trap {
        // 自己没花多少，时间都在宿主函数里或者在等 CPU，撞上的是总时长的上限。
        // It used little itself; the time went to host functions or to waiting for a CPU until the
        // limit on the whole call.
        Some(Trap::Interrupt) if meter.stalled() => {
            format!("interrupted after {} ms in all", limits::WALL_CAP_MS)
        }
        Some(Trap::Interrupt) => format!("interrupted after exceeding its {budget_ms} ms budget"),
        Some(trap) => format!("trapped: {trap}"),
        None => format!("failed: {}", error.root_cause()),
    };
    if let Some(at) = meter.interrupted {
        reason += &format!(" ({} ms of CPU in {} ms)", at.cpu_ms, at.wall_ms);
    }
    if let Some(trace) = error.downcast_ref::<WasmBacktrace>() {
        let names = trace.frames().iter().map(|frame| match frame.func_name() {
            Some(name) => format!("{:#}", rustc_demangle::demangle(name)),
            None => format!("function {}", frame.func_index()),
        });
        reason += &stack(names, trap == Some(&Trap::StackOverflow));
    }
    reason
}

/// 最多写几层。 / Most frames written.
const FRAMES: usize = 8;

/// 标准库和语言运行时的函数，作者认不得，跳过。
/// Functions of the standard library and the language runtime, which tell the author nothing.
fn plumbing(name: &str) -> bool {
    let name = name.trim_start_matches(['<', '&']);
    [
        "std::", "core::", "alloc::", "__rust", "rust_", "abort", "__rdl", "_start", "cabi_",
    ]
    .iter()
    .any(|prefix| name.starts_with(prefix))
}

fn stack(names: impl Iterator<Item = String>, overflow: bool) -> String {
    // 连着重复的合成一个，记住重复了几次。 / Repeats in a row become one, with their number.
    let mut frames: Vec<(String, usize)> = Vec::new();
    let mut skipped = None;
    let mut count = std::collections::HashMap::<String, usize>::new();
    for name in names {
        if overflow {
            *count.entry(name.clone()).or_default() += 1;
        }
        if plumbing(&name) {
            skipped.get_or_insert(name);
        } else if let Some((last, times)) = frames.last_mut()
            && *last == name
        {
            *times += 1;
        } else {
            frames.push((name, 1));
        }
    }
    if frames.is_empty() {
        frames.extend(skipped.map(|name| (name, 1)));
    }
    let mut text = String::new();
    for (at, (name, times)) in frames.iter().take(FRAMES).enumerate() {
        text += if at == 0 { ", in " } else { " < " };
        text += name;
        if *times > 1 {
            text += &format!(" ({times} times)");
        }
    }
    if frames.len() > FRAMES {
        text += " < ...";
    }
    if count.values().any(|times| *times > 16) {
        text += "; this looks like endless recursion";
    }
    text
}

/// 状态码的名字和数字。 / A status by name and number.
pub(crate) fn status_name(code: i32) -> String {
    let status = Status(code.saturating_abs());
    match status.name() {
        Some(name) => format!("{name} ({})", status.0),
        None => format!("{code}"),
    }
}

impl Guest {
    /// 编译一个组件，读清单，在第一个实例上跑 `load`。失败时返回原因，不留下任何登记。
    /// Compile a component, read its manifest and run `load` on the first instance. A
    /// failure returns its reason and leaves no registration behind.
    pub(crate) fn load(engine: &Engine, index: u32, path: &Path) -> Result<Self, String> {
        let stem = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .filter(|stem| valid_id(stem))
            .ok_or("the file name must use lowercase letters, digits and underscores")?;
        let size = path.metadata().map_err(|e| e.to_string())?.len();
        if size > limits::COMPONENT_BYTES {
            return Err(format!(
                "{size} bytes exceeds the {} byte limit",
                limits::COMPONENT_BYTES
            ));
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let component = Component::new(engine, &bytes).map_err(|e| format!("{e:#}"))?;
        let mut linker = Linker::<State>::new(engine);
        wit::Plugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |state| state)
            .and_then(|()| wasi::define(&mut linker, &component, engine))
            .map_err(|e| format!("{e:#}"))?;
        let pre = linker
            .instantiate_pre(&component)
            .map_err(|e| format!("{e:#}"))?;
        let exports = Index::new(&component)?;
        let config_path = path.with_extension("toml");
        let config = match config_path.metadata() {
            Ok(meta) if meta.len() > limits::CONFIG_BYTES => {
                return Err(format!(
                    "{} exceeds the {} byte limit",
                    config_path.display(),
                    limits::CONFIG_BYTES
                ));
            }
            Ok(_) => std::fs::read_to_string(&config_path).map_err(|e| e.to_string())?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.to_string()),
        };

        // Fixed path under the same restart marker as native plugins. No guest-supplied
        // pathname or directory handle crosses the component boundary.
        let state_path = path
            .ancestors()
            .nth(3)
            .ok_or("missing plugin root")?
            .join(".dev-state")
            .join(format!("wasm.{stem}.bin"));
        let state = crate::restart::read(&state_path)?;
        let shared = Arc::new(Shared::new(index, stem.to_owned(), exports));
        BUSY.fetch_add(1, Ordering::SeqCst);
        clock::entering();
        let first = (|| {
            let mut instance = instantiate(engine, &pre, &shared, Phase::Manifest, None)?;
            let manifest = call(
                &mut instance,
                limits::LIFECYCLE_BUDGET_MS,
                |exports, store| exports.call_manifest(store),
            )?;
            let manifest = Manifest::parse(&manifest, stem)?;
            instance.store.data_mut().phase = Phase::Load;
            let status = call(
                &mut instance,
                limits::LIFECYCLE_BUDGET_MS,
                |exports, store| exports.call_load(store, &config),
            )?;
            if status != 0 {
                return Err(format!("load returned {}", status_name(status)));
            }
            if let Some(bytes) = &state {
                instance.store.data_mut().phase = Phase::Manifest;
                let status = call(
                    &mut instance,
                    limits::LIFECYCLE_BUDGET_MS,
                    |exports, store| exports.call_restore_dev_state(store, bytes),
                )?;
                if status != 0 {
                    return Err(format!(
                        "restore-dev-state returned {}",
                        status_name(status)
                    ));
                }
            }
            // 存过的数据现在就读进来，免得第一个用到它的回调等磁盘。读不了的已经写进日志，用到时再报错。
            // Read saved data now so the first callback using it does not wait for the disk. What
            // cannot be read is in the log by now and fails when used.
            instance.store.data_mut().phase = Phase::Load;
            let _ = instance.store.data_mut().warm();
            instance.store.data_mut().phase = Phase::Run;
            Ok((manifest, instance))
        })();
        BUSY.fetch_sub(1, Ordering::SeqCst);
        let (manifest, instance) = first?;
        let minor = manifest.minor().unwrap_or(WIT_MINOR);
        let forms = instance.exports.forms();

        let count = match manifest.instances {
            Instances::Single => 1,
            Instances::Pooled => pool_size(),
        };
        let slots: Box<[Slot]> = (0..count).map(|_| Slot::default()).collect();
        // 第一个实例放在装载线程自己的位置上。 / The first instance takes the loading thread's slot.
        *slots[home() % count].instance.lock() = Some(instance);
        Ok(Self {
            shared,
            state_path,
            version: manifest.version,
            instances: manifest.instances,
            minor,
            config,
            pre,
            forms,
            slots,
            patient: Mutex::new(()),
        })
    }

    /// 借一个实例。顶层调用先试本线程固定的位置，忙就找别的空位，都忙就限时等自己的位置，
    /// 等不到返回 `None`。嵌套调用（本线程已经在某个 guest 里）只找空位，从不等待。借到的
    /// 位置里还没有实例时就地创建并重放 `load`。
    ///
    /// Borrow an instance. A top-level call tries this thread's own slot, then any free
    /// slot, then waits a bounded time for its own; `None` when that times out. A nested
    /// call (this thread is already inside a guest) only takes free slots and never waits.
    /// An empty slot gets its instance created and `load` replayed on the spot.
    pub(crate) fn acquire(&self, engine: &Engine, wait: Wait) -> Result<Lease<'_>, Skip> {
        let count = self.slots.len();
        let home = home() % count;
        let depth = DEPTH.get();
        if depth >= limits::GUEST_DEPTH {
            self.slots[home]
                .nested_skips
                .fetch_add(1, Ordering::Relaxed);
            return Err(Skip::Nested);
        }
        let mut taken = self.slots[home]
            .instance
            .try_lock()
            .map(|guard| (home, guard));
        if taken.is_none() {
            taken = self.free(home);
            if taken.is_some() {
                self.slots[home].other_slot.fetch_add(1, Ordering::Relaxed);
            }
        }
        if taken.is_none() {
            if depth > 0 {
                self.slots[home]
                    .nested_skips
                    .fetch_add(1, Ordering::Relaxed);
                return Err(Skip::Nested);
            }
            let slot = &self.slots[home];
            let borrow = slot.calls.load(Ordering::Relaxed);
            if wait == Wait::Event && borrow != 0 && slot.given_up.load(Ordering::Relaxed) == borrow
            {
                slot.timeouts.fetch_add(1, Ordering::Relaxed);
                return Err(Skip::Busy);
            }
            let started = Instant::now();
            let limit = wait.limit();
            if wait != Wait::Login {
                taken = slot.instance.try_lock_for(limit).map(|guard| (home, guard));
            } else if let Some(_turn) = self.patient.try_lock_for(limit) {
                // 本线程的位置可能正巧最慢，隔一会儿就看看别的。
                // This thread's slot may be the slowest, so look at the others now and then.
                while taken.is_none() && started.elapsed() < limit {
                    taken = self.slots[home]
                        .instance
                        .try_lock_for(limits::ACQUIRE_WAIT)
                        .map(|guard| (home, guard))
                        .or_else(|| self.free(home));
                }
            }
            let nanos = started.elapsed().as_nanos() as u64;
            slot.wait_nanos.fetch_add(nanos, Ordering::Relaxed);
            slot.wait_max.fetch_max(nanos, Ordering::Relaxed);
            if taken.is_none() {
                slot.timeouts.fetch_add(1, Ordering::Relaxed);
                // 等的时候换过人就不算，只是人多。 / With another occupant by now it is merely crowded.
                if wait == Wait::Event && slot.calls.load(Ordering::Relaxed) == borrow {
                    slot.given_up.store(borrow, Ordering::Relaxed);
                }
                return Err(Skip::Busy);
            }
            slot.waited.fetch_add(1, Ordering::Relaxed);
        }
        let (at, guard) = taken.expect("a slot was taken");
        let slot = &self.slots[at];
        // 只有持有这把锁的线程写这个计数。 / Only the lock holder writes this counter.
        slot.calls
            .store(slot.calls.load(Ordering::Relaxed) + 1, Ordering::Relaxed);
        slot.running.store(true, Ordering::SeqCst);
        clock::entering();
        DEPTH.set(depth + 1);
        let mut lease = Lease { slot, guard };
        if lease.guard.is_none() {
            match self.replay(engine) {
                Ok(instance) => *lease.guard = Some(instance),
                Err(reason) => return Err(Skip::Failed(reason)),
            }
        }
        Ok(lease)
    }

    /// 除 `home` 以外的任何空位。 / Any free slot other than `home`.
    fn free(&self, home: usize) -> Option<(usize, MutexGuard<'_, Option<Box<Instance>>>)> {
        let count = self.slots.len();
        (1..count).find_map(|step| {
            let at = (home + step) % count;
            self.slots[at].instance.try_lock().map(|guard| (at, guard))
        })
    }

    fn replay(&self, engine: &Engine) -> Result<Box<Instance>, String> {
        let mut instance = instantiate(
            engine,
            &self.pre,
            &self.shared,
            Phase::Replay,
            Some(self.forms.clone()),
        )?;
        let status = call(
            &mut instance,
            limits::LIFECYCLE_BUDGET_MS,
            |exports, store| exports.call_load(store, &self.config),
        )?;
        if status != 0 {
            return Err(format!(
                "returned {} from load, unlike the first one",
                status_name(status)
            ));
        }
        instance.store.data_mut().phase = Phase::Run;
        Ok(instance)
    }

    /// 是否有实例正在运行。 / Whether any instance is running.
    pub(crate) fn running(&self) -> bool {
        self.slots
            .iter()
            .any(|slot| slot.running.load(Ordering::SeqCst))
    }

    /// 累计调用数，给时钟判断是否空闲。 / Total calls, for the clock's idle check.
    pub(crate) fn calls(&self) -> u64 {
        self.slots
            .iter()
            .map(|slot| slot.calls.load(Ordering::Relaxed))
            .sum()
    }

    /// 取实例的累计数字。 / Totals of instance borrowing.
    pub(crate) fn stats(&self) -> PoolStats {
        let mut stats = PoolStats {
            slots: self.slots.len(),
            ..PoolStats::default()
        };
        for slot in &self.slots {
            // 正在运行的位置一定有实例；空闲的看一眼。 / A running slot has an instance; peek at idle ones.
            let live = match slot.instance.try_lock() {
                Some(guard) => guard.is_some(),
                None => true,
            };
            stats.live += usize::from(live);
            stats.calls += slot.calls.load(Ordering::Relaxed);
            stats.other_slot += slot.other_slot.load(Ordering::Relaxed);
            stats.waited += slot.waited.load(Ordering::Relaxed);
            stats.wait_nanos += slot.wait_nanos.load(Ordering::Relaxed);
            stats.wait_max_nanos = stats
                .wait_max_nanos
                .max(slot.wait_max.load(Ordering::Relaxed));
            stats.timeouts += slot.timeouts.load(Ordering::Relaxed);
            stats.nested_skips += slot.nested_skips.load(Ordering::Relaxed);
        }
        stats
    }

    /// 丢掉全部实例，等正在跑的回调结束。 / Drop every instance, waiting for running callbacks.
    pub(crate) fn clear(&self) {
        for slot in &self.slots {
            slot.instance.lock().take();
        }
    }
}

/// 没借到实例的原因。 / Why no instance was borrowed.
pub(crate) enum Skip {
    /// 顶层调用等满了时限。 / A top-level call waited out its limit.
    Busy,
    /// 嵌套调用没有空闲实例，或者嵌套太深。 / A nested call found no free instance or nests too deep.
    Nested,
    /// 新实例创建或重放 `load` 失败。 / Creating an instance or replaying `load` failed.
    Failed(String),
}

fn instantiate(
    engine: &Engine,
    pre: &InstancePre<State>,
    shared: &Arc<Shared>,
    phase: Phase,
    forms: Option<Arc<Forms>>,
) -> Result<Box<Instance>, String> {
    let mut store = Store::new(engine, State::new(shared.clone(), phase));
    store.limiter(|state| &mut state.limits);
    store.epoch_deadline_callback(|mut context| Ok(context.data_mut().meter.tick()));
    store.data_mut().meter.begin(limits::LIFECYCLE_BUDGET_MS);
    store.set_epoch_deadline(1);
    let instance = pre
        .instantiate(&mut store)
        .map_err(|e| describe(&e, limits::LIFECYCLE_BUDGET_MS, &store.data().meter))?;
    let exports = Exports::new(&shared.exports, &instance, &mut store, forms)?;
    Ok(Box::new(Instance { store, exports }))
}

/// 在一个实例上跑一次导出，带预算。 / Run one export on an instance under a budget.
pub(crate) fn call<R>(
    instance: &mut Instance,
    budget_ms: u64,
    run: impl FnOnce(&Exports, &mut Store<State>) -> wasmtime::Result<R>,
) -> Result<R, String> {
    let state = instance.store.data_mut();
    state.queries_left = limits::QUERIES;
    state.permissions_left = limits::PERMISSION_CHECKS;
    state.said.take();
    state.meter.begin(budget_ms);
    instance.store.set_epoch_deadline(1);
    run(&instance.exports, &mut instance.store)
        .map_err(|error| describe(&error, budget_ms, &instance.store.data().meter))
}

/// 借出的实例；离开作用域时归还。 / A borrowed instance, returned when it leaves scope.
pub(crate) struct Lease<'a> {
    slot: &'a Slot,
    guard: MutexGuard<'a, Option<Box<Instance>>>,
}

impl Lease<'_> {
    /// 借到的实例。 / The borrowed instance.
    pub(crate) fn instance(&mut self) -> &mut Instance {
        self.guard
            .as_mut()
            .expect("a lease always holds an instance")
    }

    /// 丢掉这个实例和它的全部内存，归还空位；下次借到时另建一个。返回它是第几个实例。
    /// Drop this instance with all its memory and return the empty slot; the next borrow
    /// creates another. Returns the number of the instance.
    pub(crate) fn discard(mut self) -> Option<u32> {
        self.guard.take().map(|instance| instance.store.data().id)
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.slot.running.store(false, Ordering::Release);
        DEPTH.set(DEPTH.get().saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifests_are_checked_against_the_file_name_and_contract() {
        let text = "id = \"demo\"\nversion = \"1.0.0\"\nabi = \"1.2\"\ninstances = \"single\"\nname = \"x\"";
        let manifest = Manifest::parse(text, "demo").unwrap();
        assert_eq!(manifest.instances, Instances::Single);
        assert_eq!(manifest.minor(), Some(2));
        assert!(Manifest::parse(text, "other").is_err());
        let pooled = Manifest::parse("id = \"a\"\nversion = \"1\"\nabi = \"1.0\"", "a").unwrap();
        assert_eq!(pooled.instances, Instances::Pooled);
        for abi in ["1.5", "2.0", "1", "x.y"] {
            let text = format!("id = \"a\"\nversion = \"1\"\nabi = \"{abi}\"");
            assert!(Manifest::parse(&text, "a").is_err(), "{abi}");
        }
        assert!(
            Manifest::parse(
                "id = \"a\"\nversion = \"1\"\nabi = \"1.2\"\ninstances = \"many\"",
                "a"
            )
            .is_err()
        );
    }

    #[test]
    fn a_stack_names_the_authors_functions() {
        let names = |list: &[&str]| -> Vec<String> { list.iter().map(|s| s.to_string()).collect() };
        let panicked = names(&[
            "__rust_start_panic",
            "core::panicking::panic",
            "demo::sell",
            "shop::on_command",
        ]);
        assert_eq!(
            stack(panicked.into_iter(), false),
            ", in demo::sell < shop::on_command"
        );
        let deep = std::iter::repeat_n("demo::fill".to_owned(), 900);
        assert_eq!(
            stack(deep.chain(names(&["demo::start"])), true),
            ", in demo::fill (900 times) < demo::start; this looks like endless recursion"
        );
        assert_eq!(
            stack(names(&["core::fmt::write"]).into_iter(), false),
            ", in core::fmt::write"
        );
        let many = (0..20).map(|n| format!("f{n}"));
        assert!(stack(many, false).ends_with("f7 < ..."));
        assert_eq!(status_name(-5), "INVALID (5)");
        assert_eq!(status_name(200), "200");
    }

    #[test]
    fn ids_use_the_native_alphabet() {
        assert!(valid_id("spawn_guard2"));
        for id in ["", "Guard", "a-b", "a/b", "a.b"] {
            assert!(!valid_id(id), "{id}");
        }
    }
}
