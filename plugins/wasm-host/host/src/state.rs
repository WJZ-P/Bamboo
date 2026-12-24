//! 每个实例的宿主状态：所属 guest、调用阶段、计时和事件编辑。
//! Per-instance host state: the owning guest, call phase, metering and event edits.
use crate::{clock, exports::Index, kv, limits};
use mc_bamboo_plugin_abi as abi;
use parking_lot::Mutex;
use std::{
    cell::Cell,
    collections::HashMap,
    sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    time::Instant,
};
use wasmtime::{StoreLimits, StoreLimitsBuilder, UpdateDeadline};

/// 一个 guest 里所有实例共用的部分。 / The part shared by every instance of one guest.
pub(crate) struct Shared {
    /// 在本次装载里的序号。 / Index within this load.
    pub index: u32,
    /// 清单里的 id。 / Manifest id.
    pub id: String,
    disabled: AtomicBool,
    failure: Mutex<Option<String>>,
    pub tasks: Mutex<Tasks>,
    /// 这次运行取得的加载票；真的是要留过重启的，停用时不交回去。
    /// Tickets acquired in this run; true for those kept over a restart, which stay when disabled.
    pub tickets: Mutex<Vec<(u64, bool)>>,
    /// 还没放掉的结构模板。 / Structures not freed yet.
    pub structures: Held,
    /// 打开着的离线存档。 / Offline saves that are open.
    pub saves: Held,
    /// 有主人没了、还没还成的句柄。每次借实例都看一眼。
    /// Some handle lost its holder and is not given back yet. Looked at whenever an instance is
    /// borrowed.
    pub owing: AtomicBool,
    /// 已经建过几个实例，从 1 编号。 / Instances created so far, numbered from 1.
    instances: AtomicU32,
    /// 它有哪些导出。 / The exports it has.
    pub exports: Index,
    /// `kv-*` 的数据。 / The `kv-*` data.
    pub store: kv::Store,
    faults: Mutex<(Option<Instant>, u32)>,
    faulted: AtomicU64,
    log: Mutex<LogWindow>,
    warned: [Mutex<Option<Instant>>; Warning::COUNT],
}

/// 各自限频的警告。 / Warnings, each limited on its own.
#[derive(Clone, Copy)]
pub(crate) enum Warning {
    /// 顶层回调没等到实例。 / A top-level callback found no instance.
    Busy,
    /// 嵌套回调没有空闲实例。 / A nested callback found no instance.
    Nested,
    /// 空间查询用完了。 / Out of spatial queries.
    Queries,
    /// 权限查询用完了。 / Out of permission checks.
    Permissions,
    /// 要回调却没有导出。 / A callback was asked for without the export.
    Export,
    /// 一块里的方块实体数据太多。 / Too much block entity data in a chunk.
    Chunk,
}

impl Warning {
    const COUNT: usize = 6;
}

struct LogWindow {
    started: Instant,
    lines: u32,
    dropped: u64,
}

impl Shared {
    pub(crate) fn new(index: u32, id: String, exports: Index) -> Self {
        Self {
            index,
            id,
            disabled: AtomicBool::new(false),
            failure: Mutex::new(None),
            tasks: Mutex::new(Tasks::default()),
            tickets: Mutex::new(Vec::new()),
            structures: Held::default(),
            saves: Held::default(),
            owing: AtomicBool::new(false),
            instances: AtomicU32::new(0),
            exports,
            store: kv::Store::default(),
            faults: Mutex::new((None, 0)),
            faulted: AtomicU64::new(0),
            log: Mutex::new(LogWindow {
                started: Instant::now(),
                lines: 0,
                dropped: 0,
            }),
            warned: Default::default(),
        }
    }

    /// 这个 guest 是否已被停用。 / Whether this guest was disabled.
    #[inline]
    pub(crate) fn disabled(&self) -> bool {
        self.disabled.load(Ordering::Relaxed)
    }

    /// 停用原因。 / Why it was disabled.
    pub(crate) fn failure(&self) -> Option<String> {
        self.failure.lock().clone()
    }

    /// 停用这个 guest，只记第一次的原因。返回是否是第一次。
    /// Disable this guest, keeping the first reason; returns whether this was the first.
    pub(crate) fn disable(&self, reason: &str) -> bool {
        let first = !self.disabled.swap(true, Ordering::SeqCst);
        if first {
            *self.failure.lock() = Some(reason.to_owned());
        }
        first
    }

    /// 记一次 trap 或超时，返回这一分钟里的第几次。
    /// Count a trap or a timeout; returns which one it is within the minute.
    pub(crate) fn fault(&self) -> u32 {
        self.faulted.fetch_add(1, Ordering::Relaxed);
        let mut faults = self.faults.lock();
        if faults
            .0
            .is_none_or(|started| started.elapsed() >= limits::FAULT_WINDOW)
        {
            *faults = (Some(Instant::now()), 0);
        }
        faults.1 += 1;
        faults.1
    }

    /// 一共出过几次错。 / Faults so far.
    pub(crate) fn faulted(&self) -> u64 {
        self.faulted.load(Ordering::Relaxed)
    }

    /// 这一行日志能不能写；能写时返回此前被丢掉的行数。
    /// Whether a log line may be written, with the number of lines dropped before it.
    pub(crate) fn log_allowed(&self) -> Option<u64> {
        let mut window = self.log.lock();
        if window.started.elapsed().as_secs() >= 1 {
            window.started = Instant::now();
            window.lines = 0;
        }
        if window.lines >= limits::LOG_LINES_PER_SECOND {
            window.dropped += 1;
            return None;
        }
        window.lines += 1;
        Some(std::mem::take(&mut window.dropped))
    }

    /// 这种警告是否到了可以再写一条的时候。 / Whether another line of this warning is due.
    pub(crate) fn due(&self, warning: Warning) -> bool {
        let mut last = self.warned[warning as usize].lock();
        if last.is_some_and(|at| at.elapsed() < limits::SKIP_WARNING_EVERY) {
            return false;
        }
        *last = Some(Instant::now());
        true
    }
}

/// 一种要自己还的句柄归谁：结构模板、离线存档。句柄只是一个数，拿着它的实例被丢掉以后没人还得了：
/// 模板占着 256 份的名额，存档让别人一直打不开这个人，所以在这里记着，由宿主替它还。别的实例用过的就
/// 算整个组件的，丢掉谁都不还，停用时才还。
///
/// Who holds which handle of a kind that must be given back: structures and offline saves. A handle
/// is a mere number: once the instance keeping it is discarded nobody can give it back, and a
/// structure takes one of 256 places while an open save keeps everyone else out. They are noted here
/// and the host gives them back. One that another instance has used belongs to the whole component
/// and stays until that is disabled, whichever instance goes.
#[derive(Default)]
pub(crate) struct Held(Mutex<HashMap<u64, u32>>);

/// 归整个组件。 / Belongs to the whole component.
const COMMON: u32 = 0;
/// 主人没了，还没还成。 / Its holder is gone and it could not be freed yet.
const STRAY: u32 = u32::MAX;

impl Held {
    /// 一个实例拿到一份。 / An instance got one.
    pub(crate) fn gained(&self, instance: u32, handle: u64) {
        self.0.lock().insert(handle, instance);
    }
    /// 一个实例用了一份。返回它是不是这个组件的。
    /// An instance used one. Returns whether it is this component's.
    pub(crate) fn used(&self, instance: u32, handle: u64) -> bool {
        let mut held = self.0.lock();
        let Some(holder) = held.get_mut(&handle) else {
            return false;
        };
        if *holder != instance {
            *holder = COMMON;
        }
        true
    }
    /// 放掉了一份。 / One was freed.
    pub(crate) fn freed(&self, _: u32, handle: u64) {
        self.0.lock().remove(&handle);
    }
    /// 一个实例没了。 / An instance is gone.
    pub(crate) fn lost(&self, instance: u32) {
        let mut held = self.0.lock();
        for holder in held.values_mut().filter(|holder| **holder == instance) {
            *holder = STRAY;
        }
    }
    /// 该还的。没还成的照旧记着。 / Those to free; one that could not be stays noted.
    pub(crate) fn strays(&self) -> Vec<u64> {
        let held = self.0.lock();
        let strays = held.iter().filter(|(_, holder)| **holder == STRAY);
        strays.map(|(&handle, _)| handle).collect()
    }
    /// 组件停用，全部要还。 / The component is disabled, so all of them.
    pub(crate) fn all(&self) -> Vec<u64> {
        self.0.lock().keys().copied().collect()
    }
    /// 有几份。 / How many there are.
    pub(crate) fn len(&self) -> usize {
        self.0.lock().len()
    }
}

/// 还没执行的任务：令牌对应 guest 自己的 `user`。
/// Pending tasks: a token maps to the guest's own `user`.
#[derive(Default)]
pub(crate) struct Tasks {
    entries: Vec<(u32, Option<u64>)>,
    // Only for cancellable tasks. Never expose native IDs across guests.
    timers: std::collections::BTreeMap<u64, (abi::Handle, bool)>,
    free: Vec<u16>,
    live: usize,
}

impl Tasks {
    /// 记下一个任务，返回交给原生宿主的令牌；满了返回 `None`。
    /// Record a task and return the token handed to the native host, or `None` when full.
    pub(crate) fn insert(&mut self, guest: u32, user: u64) -> Option<u64> {
        if self.live >= limits::PENDING_TASKS {
            return None;
        }
        let slot = match self.free.pop() {
            Some(slot) => slot,
            None => {
                if self.entries.len() > u16::MAX as usize {
                    return None;
                }
                self.entries.push((0, None));
                (self.entries.len() - 1) as u16
            }
        };
        let entry = &mut self.entries[usize::from(slot)];
        entry.0 = entry.0.checked_add(1)?;
        entry.1 = Some(user);
        self.live += 1;
        Some((u64::from(guest) << 48) | (u64::from(entry.0) << 16) | u64::from(slot))
    }

    pub(crate) fn bind(&mut self, token: u64, id: abi::Handle, repeating: bool) {
        self.timers.insert(token, (id, repeating));
    }

    pub(crate) fn timer(&self, token: u64) -> Option<abi::Handle> {
        self.timers.get(&token).map(|&(id, _)| id)
    }

    pub(crate) fn deliver(&mut self, token: u64, retired: bool) -> Option<u64> {
        if !retired && self.timers.get(&token).is_some_and(|&(_, repeat)| repeat) {
            return self.entries.get(usize::from(token as u16))?.1;
        }
        self.take(token)
    }

    /// 取走令牌对应的任务；过期或重复的令牌返回 `None`。
    /// Take the task of a token; stale or repeated tokens return `None`.
    pub(crate) fn take(&mut self, token: u64) -> Option<u64> {
        let slot = (token & 0xFFFF) as u16;
        let generation = (token >> 16) as u32;
        let entry = self.entries.get_mut(usize::from(slot))?;
        if entry.0 != generation {
            return None;
        }
        let user = entry.1.take()?;
        self.timers.remove(&token);
        if entry.0 != u32::MAX {
            self.free.push(slot);
        }
        self.live -= 1;
        Some(user)
    }

    /// 还没执行的任务数。 / Number of pending tasks.
    pub(crate) fn live(&self) -> usize {
        self.live
    }
}

/// 令牌里的 guest 序号。 / The guest index inside a token.
pub(crate) fn token_guest(token: u64) -> usize {
    (token >> 48) as usize
}

/// 当前调用处在哪个阶段。 / The phase of the current call.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// 读清单：除了日志什么都不能调。 / Reading the manifest; only logging works.
    Manifest,
    /// 第一个实例的 `load`：登记真正生效。 / `load` of the first instance; registrations apply.
    Load,
    /// 其余实例重放 `load`：登记直接成功。 / A replayed `load`; registrations succeed without effect.
    Replay,
    /// 其余回调。 / Every other callback.
    Run,
}

/// 补全回调的输出。 / Output of a suggestion callback.
#[derive(Clone, Copy)]
pub(crate) struct SuggestOut {
    pub add: abi::SuggestionAddFn,
    pub output: *mut u8,
}
// 只在补全回调所在的线程、回调期间使用。 / Used only on the callback's thread, during it.
unsafe impl Send for SuggestOut {}

/// 本监听器对事件做的、还没提交的修改。 / This listener's uncommitted event edits.
#[derive(Default)]
pub(crate) struct Edits {
    /// 收窄后的格列表，成功返回后才交给原生宿主。 / Narrowed cells, handed over on success.
    pub blocks: Option<Vec<abi::BlockPos>>,
    /// 第一次改数值之前的原值，失败时写回去。 / The amount before the first edit, restored on failure.
    pub amount: Option<i32>,
    /// 第一次改物品之前的原列表，失败时写回去。 / The items before the first edit, restored on failure.
    pub items: Option<Vec<abi::Item>>,
}

/// 一次调用的计时。 / Metering of one call.
#[derive(Default)]
pub(crate) struct Meter {
    budget_ms: u64,
    start_tick: u64,
    cpu: Option<clock::CpuTime>,
    /// 在宿主函数里度过的时间，不算 guest 的。 / Time spent inside host functions.
    pub import_nanos: u64,
    /// 打断那一刻的用时，写进停用原因。 / Times at the interruption, for the reason text.
    pub interrupted: Option<Interrupted>,
}

/// 打断时用掉的 CPU 时间和经过的墙上时间，毫秒。
/// CPU time used and wall time passed at an interruption, in milliseconds.
#[derive(Clone, Copy)]
pub(crate) struct Interrupted {
    pub cpu_ms: u64,
    pub wall_ms: u64,
}

impl Meter {
    /// 开始一次调用。 / Start one call.
    pub(crate) fn begin(&mut self, budget_ms: u64) {
        self.budget_ms = budget_ms;
        self.start_tick = clock::ticks();
        self.cpu = None;
        self.import_nanos = 0;
        self.interrupted = None;
    }

    /// 打断它的是总时长的上限，不是预算。 / Interrupted by the limit on the whole call, not its budget.
    pub(crate) fn stalled(&self) -> bool {
        self.interrupted
            .is_some_and(|at| !over_limit(self.budget_ms, at.cpu_ms * 1_000_000, 0))
    }

    /// 时钟每走一个周期、guest 还在跑时调用一次。第一次只记下线程 CPU 时间；之后本线程
    /// 用在 guest 里的 CPU 时间达到预算减一毫秒就打断，所以空转的 guest 在预算前后一个
    /// 周期内被打断，被别的线程抢走的时间不算。墙上时间另有一个宽松的硬上限。
    ///
    /// Called once per clock tick while the guest still runs. The first call only records
    /// the thread CPU time; later ones interrupt once the CPU time spent in the guest
    /// reaches the budget minus one millisecond, so a spinning guest stops within a tick
    /// of its budget while preemption is not charged. A loose wall-clock cap also applies.
    pub(crate) fn tick(&mut self) -> UpdateDeadline {
        let Some(cpu) = &self.cpu else {
            self.cpu = Some(clock::CpuTime::start());
            self.import_nanos = 0;
            return UpdateDeadline::Continue(1);
        };
        let used = cpu.nanos().saturating_sub(self.import_nanos);
        let wall = clock::ticks().saturating_sub(self.start_tick);
        if over_limit(self.budget_ms, used, wall) {
            self.interrupted = Some(Interrupted {
                cpu_ms: used / 1_000_000,
                wall_ms: wall,
            });
            UpdateDeadline::Interrupt
        } else {
            UpdateDeadline::Continue(1)
        }
    }
}

/// 用掉 `used` 纳秒 CPU、过了 `wall` 毫秒的调用该不该打断。
/// Whether a call that used `used` CPU nanoseconds in `wall` milliseconds is interrupted.
fn over_limit(budget_ms: u64, used: u64, wall: u64) -> bool {
    used >= budget_ms.saturating_sub(1).saturating_mul(1_000_000) || wall >= limits::WALL_CAP_MS
}

/// 存在每个实例的 store 里的数据。 / Data kept in every instance's store.
pub(crate) struct State {
    pub shared: std::sync::Arc<Shared>,
    /// 组件里第几个实例，从 1 起。 / Which instance of the component this is, from 1.
    pub id: u32,
    pub phase: Phase,
    /// 组件宿主自己拒绝了最近一次失败的调用时，为什么。
    /// Why, when it was the component host itself that turned down the last failed call.
    pub said: Cell<Option<Box<str>>>,
    pub suggest: Option<SuggestOut>,
    pub edits: Edits,
    pub reply: Option<abi::NetworkReplyFn>,
    pub meter: Meter,
    pub queries_left: u16,
    pub permissions_left: u16,
    /// 标准输出和标准错误还没换行的部分。 / Unfinished lines of standard output and error.
    pub lines: [Vec<u8>; 2],
    pub limits: StoreLimits,
}

impl State {
    pub(crate) fn new(shared: std::sync::Arc<Shared>, phase: Phase) -> Self {
        Self {
            id: shared.instances.fetch_add(1, Ordering::Relaxed) + 1,
            shared,
            phase,
            said: Cell::new(None),
            suggest: None,
            edits: Edits::default(),
            reply: None,
            meter: Meter::default(),
            queries_left: 0,
            permissions_left: 0,
            lines: Default::default(),
            limits: StoreLimitsBuilder::new()
                .memory_size(limits::MEMORY_BYTES)
                .table_elements(limits::TABLE_ELEMENTS)
                .instances(limits::CORE_INSTANCES)
                .tables(limits::TABLES)
                .memories(limits::MEMORIES)
                .build(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shared() -> Shared {
        Shared::new(0, "demo".into(), Index::empty())
    }

    #[test]
    fn faults_are_counted_within_a_minute() {
        let shared = shared();
        assert_eq!([shared.fault(), shared.fault()], [1, 2]);
        let past = Instant::now().checked_sub(limits::FAULT_WINDOW);
        if let Some(past) = past {
            shared.faults.lock().0 = Some(past);
            assert_eq!(shared.fault(), 1);
        }
    }

    #[test]
    fn task_tokens_are_single_use_and_bounded() {
        let mut tasks = Tasks::default();
        let first = tasks.insert(3, 77).unwrap();
        assert_eq!(token_guest(first), 3);
        assert_eq!(tasks.take(first), Some(77));
        assert_eq!(tasks.take(first), None);
        // 复用同一个位置的新令牌和旧令牌不同。 / A reused slot yields a different token.
        let second = tasks.insert(3, 78).unwrap();
        assert_ne!(first, second);
        assert_eq!(tasks.take(first), None);
        assert_eq!(tasks.take(second), Some(78));
        for user in 0..limits::PENDING_TASKS as u64 {
            assert!(tasks.insert(0, user).is_some());
        }
        assert_eq!(tasks.insert(0, 0), None);
        assert_eq!(tasks.live(), limits::PENDING_TASKS);
    }

    #[test]
    fn handles_go_with_the_instance_that_alone_knew_them() {
        let held = Held::default();
        for (instance, handle) in [(1, 10), (1, 11), (1, 12), (2, 20)] {
            held.gained(instance, handle);
        }
        assert!(held.used(1, 10));
        // 二号实例用过 11，它就不随一号走。 / The second instance used 11, so it outlives the first.
        held.used(2, 11);
        held.used(1, 11);
        held.freed(2, 12);
        // 别的组件的、早没了的。 / Foreign or long gone.
        assert!(!held.used(1, 99));
        assert!(held.strays().is_empty());
        held.lost(1);
        assert_eq!(held.strays(), [10]);
        // 没还成就一直欠着。 / It is owed until it is freed.
        held.lost(3);
        assert_eq!(held.strays(), [10]);
        held.freed(0, 10);
        assert!(held.strays().is_empty());
        let mut all = held.all();
        all.sort_unstable();
        assert_eq!((all, held.len()), (vec![11, 20], 2));
    }

    #[test]
    fn a_guest_keeps_its_first_failure() {
        let shared = shared();
        assert!(!shared.disabled());
        assert!(shared.disable("first"));
        assert!(!shared.disable("second"));
        assert!(shared.disabled());
        assert_eq!(shared.failure().as_deref(), Some("first"));
    }

    #[test]
    fn log_lines_are_dropped_past_the_rate() {
        let shared = shared();
        for _ in 0..limits::LOG_LINES_PER_SECOND {
            assert_eq!(shared.log_allowed(), Some(0));
        }
        assert_eq!(shared.log_allowed(), None);
        assert_eq!(shared.log_allowed(), None);
    }
}

#[cfg(test)]
mod meter_tests {
    use super::{Interrupted, Meter, over_limit};

    #[test]
    fn waiting_for_a_cpu_is_not_the_guests_fault() {
        // 5 ms 预算，只算了 0.1 ms，却有半秒分不到 CPU。
        // A 5 ms budget, 0.1 ms of work, and half a second without a CPU.
        assert!(!over_limit(5, 100_000, 500));
        assert!(over_limit(5, 4_000_000, 4));
        assert!(over_limit(5, 100_000, 2000));
    }

    #[test]
    fn the_reason_tells_the_budget_from_the_overall_limit() {
        let stopped = |cpu_ms, wall_ms| Meter {
            budget_ms: 5,
            interrupted: Some(Interrupted { cpu_ms, wall_ms }),
            ..Meter::default()
        };
        assert!(!stopped(4, 2010).stalled());
        assert!(stopped(0, 2000).stalled());
        assert!(!Meter::default().stalled());
    }
}
