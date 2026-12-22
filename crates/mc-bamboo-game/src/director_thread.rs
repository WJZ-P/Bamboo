//! Director 线程（D2）：独占交接，不加锁。
//!
//! `DirectorHost` 任一时刻只在一条线程手里。世界线程在「自己用不到宿主的窗口」
//! 里把它借给 Director 线程，窗口结束前收回：借出 = 把 `Master::host` 的 `Box`
//! 和启动时建好的占位宿主的 `Box` **交换指针**，收回 = 换回来。和岛的「拿走 / 放回」
//! 同一个套路，没有互斥量包着宿主，没有新的 `unsafe`。Director 线程只在借出窗口里
//! 收 IO / 计算池回执、推进流水线，面向岛 / 分区器的产出记进宿主的外发簿，等世界
//! 线程在固定的宿主入口按序重放。
//!
//! Director thread (D2): exclusive handoff, no locks. The `DirectorHost` is held
//! by exactly one thread at a time. The world thread lends it to the Director
//! thread inside a window where it does not need the host, and recalls it before
//! the window ends: lending **swaps pointers** between `Master::host`'s `Box`
//! and a placeholder `Box` built at startup; recalling swaps back. Same
//! take/return pattern as islands — no mutex around the host, no new `unsafe`.
//! The Director thread only collects IO / compute replies and drives the
//! pipeline during a lend, records island/partitioner output in the host's
//! outbound ledger, and the world thread replays it in order at its fixed host
//! entry points.
//!
//! ## 跨线程共享的东西（照 `island-implementation-plan.md` 5.5.6 的写法）
//!
//! | 东西 | 归谁 | 什么时候能碰 |
//! |---|---|---|
//! | `Box<DirectorHost>`（真宿主） | 借出前归世界线程，借出后归 Director 线程，收回后又归世界线程 | 靠交接槽的 `Idle → Offered → Held → Returned → Idle` 转移（空闲时 `Held → Offered`，主控可从 `Offered` 直接收回到 `Idle`）；同一时刻只有一方拿得到 `Box`，没有互斥量包着宿主本身 |
//! | 占位宿主 `Box<DirectorHost>` | 世界线程 | 借出时和 `Master::host` 交换指针，窗口里占着 `Master::host`；每个 `pub(crate)` 入口都断言手里不是它，正式（release）构建也生效 |
//! | 交接槽 `slot: Mutex<Slot>` | 两条线程 | 世界线程借出 / 取回、Director 线程取走 / 归还的那一下拿锁；宿主在手里时不拿 |
//! | `returned: Condvar` | 世界线程 | 收回时在上面等 `Slot::Returned`；Director 线程归还后 `notify_all` |
//! | `recall: AtomicBool` | 世界线程置、Director 线程读 | 世界线程借出时清 `false`、要收回时置 `true`；Director 线程每小批回执看一眼 |
//! | `stop: AtomicBool` | 世界线程置、Director 线程读 | 关服时置 `true` 并 `unpark`，Director 线程退出 |
//! | `failed: AtomicBool` | Director 线程置、世界线程读 | Director 线程 `catch_unwind` 接住 panic 后置位；世界线程下一刻开头按 R12 走关服 |
//! | `director_thread: OnceLock<Thread>` | 进程级（这一局） | 开局由世界线程写入 Director 线程的句柄；池 / IO 工作线程和世界线程借出 / 关服时各 `unpark` 一次 |
//!
//! Cross-thread shared state (following island plan 5.5.6):
//!
//! | Thing | Owner | When it may be touched |
//! |---|---|---|
//! | `Box<DirectorHost>` (real host) | World thread before lend, Director thread during lend, world thread again after recall | Moved via the handoff slot `Idle → Offered → Held → Returned → Idle` (`Held → Offered` when idle, `Offered → Idle` on direct recall); exactly one side holds the `Box` at a time, no mutex wraps the host |
//! | Placeholder `Box<DirectorHost>` | World thread | Swapped by pointer with `Master::host` on lend; holds `Master::host` during the window; every `pub(crate)` entry point asserts it is not holding it, in release builds too |
//! | `slot: Mutex<Slot>` | Both threads | Locked only when the world thread offers/takes back and the Director thread takes/returns; never while the host is held |
//! | `returned: Condvar` | World thread | Waited on for `Slot::Returned` at recall; Director thread `notify_all`s after returning |
//! | `recall: AtomicBool` | Set by world thread, read by Director thread | Cleared on lend, set on recall; Director thread checks it every small batch |
//! | `stop: AtomicBool` | Set by world thread, read by Director thread | Set with `unpark` at shutdown; Director thread exits |
//! | `failed: AtomicBool` | Set by Director thread, read by world thread | Set when `catch_unwind` catches a panic; world thread shuts down via R12 |
//! | `director_thread: OnceLock<Thread>` | Per run | World thread stores the Director thread handle at startup; pool/IO workers and lend/shutdown each `unpark` once |
//!
//! ## 借出窗口里可达的函数（逐个核对，照 `island-implementation-plan.md` 5.5.6）
//!
//! 「窗口」= `World::lend_director()` 到 `World::recall_director()` 之间。每一行写明碰不碰
//! `master.host`；碰的话写明在哪一行之前已经收回（或本轮修复收回）。判死是唯一会在窗口里
//! 碰宿主的入口：`bury` 开头调 `recall_director()`，它调到的 `chunks_of_dead`、
//! `land_withdrawn`→`hand_back_island`、`publish_player_demand` 都在收回之后。关服入口
//! 第一行就 `stop_director()`（收回 + 停线程 + join），碰宿主之前宿主已经是真的。
//! 普通轮和追赶共用 `wait_with_director`，每次等岛只借一次。`bury` 收回后本次等待不再借出。
//!
//! | 窗口 | 可达函数（文件:行） | 碰 `master.host`？ | 在哪一行之前收回 |
//! |---|---|---|---|
//! | W1 刻间 | `World::idle_until`（world/between_ticks.rs）里等铃、等下一刻 | 否（窗口里世界线程只睡节拍器） | — |
//! | W1 刻间 | `World::serve_between_ticks`（同上） | 是（处理请求可能挂票、交付区块） | `idle_until` 每一轮之前 `recall_director()`，做完再借出 |
//! | W2 分离 | `run_detached_tick` 等岛循环（world.rs:2228-2247）借 :2228 / 收 :2242、:2247 | 否（循环体只收岛、停放） | — |
//! | W2 分离 | `wait_for_island`（world.rs:2317） | 否（只碰 `master.pool` / `shutdown_requested`） | — |
//! | W2 分离 | `shut_down_without_island`（world.rs:3844） | 是（:3848/:3855/:3862/:3866） | 调用前 :2242 已 `recall_director()`；函数首行 :3845 `stop_director()` |
//! | W2 混合 | `run_hybrid_round` 和 `catch_up` 里的 `wait_with_director` | 否 | — |
//! | W2 混合 | `await_islands`（world/island_hybrid.rs:996） | 否（直接；转调下面的函数） | — |
//! | W2 混合 | `seat`（world/island_hybrid.rs:731）、`discard_zombie`（world/island_death.rs:468） | 否 | — |
//! | W2 混合 | `raise_island_panic`（world/island_hybrid.rs:845） | 否（panic unwind 由 `World::drop` world.rs:348 的 `stop_director()` 收回） | — |
//! | W2 混合 | `bury_overdue`（world/island_death.rs:172） | 否（直接；转调 `bury`） | — |
//! | W2 混合 | `bury`（world/island_death.rs:236） | 是（:377 `tickets`、:379 `lose_chunks`） | **本轮修复**：函数首行 :250 `recall_director()`，所有宿主访问在其后 |
//! | W2 混合 | `chunks_of_dead`（world/island_death.rs:396） | 是（:397 `director()`、:407 `posted_reclaims`） | 由 `bury` :280 调用，在 `bury` :250 收回之后 |
//! | W2 混合 | `land_withdrawn`（world/island_death.rs:419）→ `land_island`（world/island_hybrid.rs:661）→ `hand_back_island`（world.rs:3661）→ `accept_replies`（:3670） | 是（:3670 `accept_replies`） | 由 `bury` :262 调用，在 `bury` :250 收回之后 |
//! | W2 混合 | `publish_player_demand`（world.rs:1095）→ `set_player_demand`（:1116） | 是（:1116） | 由 `bury` :380 调用，在 `bury` :250 收回之后 |
//! | W2 混合 | `shut_down`（world.rs:3760） | 是（:3800/:3808/:3816/:3822） | 函数首行 :3766 `stop_director()`（`recall` + `stop` + `join`） |
//!
//! 窗口外的步骤包括 `turn_around`、
//! `take_in_returned`（:817）/ `land_seated`（:797）/ `drain_held`（:540）
//! / `hold_funerals`（island_death.rs:437，不碰宿主）属第 ⓪ / ④ 段；`finish_tick`
//! （world.rs:2368）/ `settle_islands`（world/island_runtime.rs:80，碰宿主）/ `hand_back`
//! （world.rs:3645）/ `inbound_phase`（:1800）/ `Master::director_step`（:4214）都在收回之后
//! 或借出之前。本轮没有发现别的漏网入口。
//!
//! 集成时复核（行号按集成后的代码刷新）：`bury_overdue` 里的慢岛报告只读岛的线程池和岛表，
//! `seat` 并进来的信箱计数只碰岛和 `master.hybrid`，收回等待先攒在 `Master` 里、到每刻的
//! 统计点才记进剖析器——都不碰宿主。宿主的字段除两项只有测试读的以外全部私有，新加的入口忘了占位检查会被
//! `every_host_entry_point_checks_the_placeholder` 点名。
//!
//! ## Functions reachable inside a lend window (per-entry check, following island plan 5.5.6)
//!
//! A "window" is between `World::lend_director()` and `World::recall_director()`. Each row
//! says whether it touches `master.host`; if so, the line at which the host was already
//! recalled (or is recalled by this round's fix). Death judgment is the only window entry
//! that touches the host: `bury` calls `recall_director()` first, and everything it reaches
//! (`chunks_of_dead`, `land_withdrawn` -> `hand_back_island`, `publish_player_demand`) runs
//! after that recall. Shutdown entries call `stop_director()` (recall + stop + join) on their
//! first line, so the host is real before it is touched. Both rounds and catch-up use
//! `wait_with_director`. It lends once per wait. A recall in `bury` ends that loan.
//!
//! | Window | Reachable function (file:line) | Touches `master.host`? | Recalled before which line |
//! |---|---|---|---|
//! | W1 inter-tick | `World::idle_until` (world/between_ticks.rs) waiting for a ring or the next tick | No (world thread only sleeps on the pacer) | — |
//! | W1 inter-tick | `World::serve_between_ticks` (same file) | Yes (requests may take tickets or deliver chunks) | `idle_until` calls `recall_director()` before each round and lends again after it |
//! | W2 detached | `run_detached_tick` island-wait loop (world.rs:2228-2247) lend :2228 / recall :2242, :2247 | No (loop only collects / parks islands) | — |
//! | W2 detached | `wait_for_island` (world.rs:2317) | No (only `master.pool` / `shutdown_requested`) | — |
//! | W2 detached | `shut_down_without_island` (world.rs:3844) | Yes (:3848/:3855/:3862/:3866) | :2242 `recall_director()` before the call; :3845 `stop_director()` on the first line |
//! | W2 hybrid | `wait_with_director` in `run_hybrid_round` and `catch_up` | No | — |
//! | W2 hybrid | `await_islands` (world/island_hybrid.rs:996) | No (directly; delegates below) | — |
//! | W2 hybrid | `seat` (world/island_hybrid.rs:731), `discard_zombie` (world/island_death.rs:468) | No | — |
//! | W2 hybrid | `raise_island_panic` (world/island_hybrid.rs:845) | No (panic unwind is recalled by `World::drop` world.rs:348 `stop_director()`) | — |
//! | W2 hybrid | `bury_overdue` (world/island_death.rs:172) | No (directly; delegates to `bury`) | — |
//! | W2 hybrid | `bury` (world/island_death.rs:236) | Yes (:377 `tickets`, :379 `lose_chunks`) | **This round's fix**: `recall_director()` on the first line :250, before every host access |
//! | W2 hybrid | `chunks_of_dead` (world/island_death.rs:396) | Yes (:397 `director()`, :407 `posted_reclaims`) | Called by `bury` :280, after `bury` :250 recall |
//! | W2 hybrid | `land_withdrawn` (world/island_death.rs:419) -> `land_island` (:661) -> `hand_back_island` (world.rs:3661) -> `accept_replies` (:3670) | Yes (:3670 `accept_replies`) | Called by `bury` :262, after `bury` :250 recall |
//! | W2 hybrid | `publish_player_demand` (world.rs:1095) -> `set_player_demand` (:1116) | Yes (:1116) | Called by `bury` :380, after `bury` :250 recall |
//! | W2 hybrid | `shut_down` (world.rs:3760) | Yes (:3800/:3808/:3816/:3822) | `stop_director()` (recall + stop + join) on the first line :3766 |
//!
//! Outside the loan window, `turn_around`,
//! `take_in_returned` (:817) / `land_seated` (:797)
//! / `drain_held` (:540) / `hold_funerals` (island_death.rs:437, no host access) belong to
//! parts 0 / 4; `finish_tick` (world.rs:2368) / `settle_islands` (world/island_runtime.rs:80,
//! touches the host) / `hand_back` (world.rs:3645) / `inbound_phase` (:1800) /
//! `Master::director_step` (:4214) run after recall or before lend. No other leaked entry
//! was found this round.
//!
//! Re-checked at integration (line numbers refreshed for the integrated code): the slow-island
//! report in `bury_overdue` only reads the island pool and the island table, the mailbox counts
//! `seat` folds in only touch the island and `master.hybrid`, and recall waits stay on `Master`
//! until the per-tick recording point puts them in the profiler: none touches the host. Every
//! host field but two that only tests read is private, and a new entry point that forgets the placeholder check is named by
//! `every_host_entry_point_checks_the_placeholder`.

use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{
        Arc, Condvar, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle, Thread},
    time::{Duration, Instant},
};

use crate::director_host::{DirectorHost, MAX_ASYNC_REPLIES};

/// 交接槽的状态机：一份真宿主要么在槽里（借出 / 归还），要么在 Director 线程手里
/// （`Held`），要么世界线程自己拿着（`Idle`）。
///
/// Handoff slot state machine: the real host is either in the slot (offered /
/// returned), held by the Director thread (`Held`), or with the world thread
/// (`Idle`).
enum Slot {
    /// 没借出：真宿主在 `Master::host` 里。
    /// Not lent: the real host is in `Master::host`.
    Idle,
    /// 已借出，等 Director 线程取走或世界线程直接收回。
    /// Available to the Director thread or for direct recall by the world thread.
    Offered(Box<DirectorHost>),
    /// Director 线程正拿着宿主跑 `async_pump`。
    /// The Director thread holds the host and runs `async_pump`.
    Held,
    /// Director 线程归还了宿主，等世界线程取回。
    /// The Director thread returned the host; the world thread takes it back.
    Returned(Box<DirectorHost>),
}

/// 世界线程和 Director 线程共享的交接 / 标志。宿主本体不在锁里。
/// Handoff / flags shared by the two threads; the host itself is not in a mutex.
struct Handoff {
    slot: Mutex<Slot>,
    /// 世界线程在 `slot` 的锁上等 `Slot::Returned`。
    /// The world thread waits on `slot`'s lock for `Slot::Returned`.
    returned: Condvar,
    recall: AtomicBool,
    stop: AtomicBool,
    failed: AtomicBool,
    /// Director 线程的句柄，供池 / IO 工作线程和世界线程 `unpark`。
    /// The Director thread's handle, `unpark`ed by workers and the world thread.
    director_thread: OnceLock<Thread>,
}

impl Handoff {
    fn new() -> Self {
        Self {
            slot: Mutex::new(Slot::Idle),
            returned: Condvar::new(),
            recall: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            failed: AtomicBool::new(false),
            director_thread: OnceLock::new(),
        }
    }

    /// 能拿到锁就取数据继续：锁中毒只可能来自本模块不会 panic 的几行，
    /// 接下来只做关服保存。
    /// Take the data even if poisoned: poison can only come from this module's
    /// panic-free lines, and only shutdown/save follows.
    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn unpark_director(&self) {
        if let Some(thread) = self.director_thread.get() {
            thread.unpark();
        }
    }
}

/// 休眠前先放下宿主，避免收回时等空闲线程重新排上。
/// Park only after releasing the host so recall never waits for an idle thread to run.
fn director_loop(handoff: Arc<Handoff>) {
    mc_bamboo_core::scope_profile::set_thread_prefix(Some("D:"));
    // 收回宿主时主控在等它把手里这一小批做完（见 `thread_priority`）。
    // The master waits for it to finish its batch when recalling (see `thread_priority`).
    mc_bamboo_core::thread_priority::raise_tick_thread();
    loop {
        thread::park();
        if handoff.stop.load(Ordering::SeqCst) {
            break;
        }
        drive_offered(&handoff);
        if handoff.stop.load(Ordering::SeqCst) || handoff.failed.load(Ordering::SeqCst) {
            break;
        }
    }
}

/// 没有回执时重新放回 `Offered`。从最后一次查回执到下一次休眠之间到的唤醒，
/// 由 `unpark` 的令牌保留。背压则要等世界线程重放外发簿，直接归还。
///
/// Reoffer an idle host. The unpark token covers replies between the last poll
/// and the next park. Backpressure needs ledger replay, so return the host outright.
fn drive_offered(handoff: &Handoff) {
    let mut host = {
        let mut guard = handoff.lock();
        match std::mem::replace(&mut *guard, Slot::Held) {
            Slot::Offered(host) => host,
            other => {
                *guard = other;
                return;
            }
        }
    };

    let idle = loop {
        if handoff.recall.load(Ordering::SeqCst)
            || handoff.stop.load(Ordering::SeqCst)
            || host.director_backpressure()
        {
            break false;
        }
        // 每小批绑定一次当前世界。宿主留在闭包外，出错仍能归还。
        // Bind the current world per batch. Keep the host outside the closure for recovery.
        let pumped = {
            let _bound = host.world_data().bind();
            catch_unwind(AssertUnwindSafe(|| host.async_pump(MAX_ASYNC_REPLIES)))
        };
        match pumped {
            Ok(0) => break true,
            Ok(_) => {}
            Err(_) => {
                handoff.failed.store(true, Ordering::SeqCst);
                break false;
            }
        }
    };

    // 持锁复查收回标志。主控要么已在等通知，要么拿到锁就能直接取走宿主。
    // Recheck under the lock. The master either needs a notification or will
    // find the host in the slot when it locks.
    let mut guard = handoff.lock();
    if idle && !handoff.recall.load(Ordering::SeqCst) {
        *guard = Slot::Offered(host);
    } else {
        *guard = Slot::Returned(host);
        drop(guard);
        handoff.returned.notify_all();
    }
}

/// 世界线程手里的 Director 线程控制器（只在开关开着时存在）。
/// The world thread's Director-thread controller (exists only with the switch on).
pub(crate) struct DirectorRuntime {
    handoff: Arc<Handoff>,
    /// 启动时建好的占位宿主；借出时和 `Master::host` 交换指针，收回后存回这里。
    /// Placeholder built at startup; swapped by pointer with `Master::host` on
    /// lend and stored back on recall.
    placeholder: Option<Box<DirectorHost>>,
    join: Option<JoinHandle<()>>,
    lent: bool,
}

impl DirectorRuntime {
    /// 起一条 Director 线程，把它的唤醒句柄装进宿主的池 / IO，建好占位宿主。
    /// 起不来按现有计算池 / IO 起不来的规则返回错误，由 `World::build` 拒绝启动。
    ///
    /// Start the Director thread, install its wake handle on the host's pool /
    /// IO, and build the placeholder. A spawn failure is returned so
    /// `World::build` can refuse to start, like the pool / IO rules.
    pub(crate) fn start(host: &mut DirectorHost) -> io::Result<Self> {
        let handoff = Arc::new(Handoff::new());
        let thread_handoff = Arc::clone(&handoff);
        let join = thread::Builder::new()
            .name("bamboo-director".to_owned())
            .spawn(move || director_loop(thread_handoff))?;
        let thread = join.thread().clone();
        let _ = handoff.director_thread.set(thread.clone());
        host.install_director_wake(thread);
        Ok(Self {
            handoff,
            placeholder: Some(Box::new(DirectorHost::placeholder())),
            join: Some(join),
            lent: false,
        })
    }

    /// 失败或退出后不再借出。
    /// Do not lend after a failure or exit.
    fn thread_gone(&self) -> bool {
        self.handoff.failed.load(Ordering::SeqCst)
            || self.join.as_ref().is_some_and(|join| join.is_finished())
    }

    /// 借出：和占位宿主交换指针，把真宿主放进交接槽，清收回标志并唤醒 Director 线程。
    /// 线程已失败 / 退出时不借。
    ///
    /// Lend: swap pointers with the placeholder, offer the host and wake the
    /// Director thread unless it already failed or exited.
    pub(crate) fn lend(&mut self, master_host: &mut Box<DirectorHost>) {
        debug_assert!(!self.lent, "the Director host is already lent");
        if self.thread_gone() {
            return;
        }
        self.handoff.recall.store(false, Ordering::SeqCst);
        std::mem::swap(
            master_host,
            self.placeholder.as_mut().expect("placeholder present"),
        );
        let real = self.placeholder.take().expect("placeholder present");
        *self.handoff.lock() = Slot::Offered(real);
        self.lent = true;
        self.handoff.unpark_director();
    }

    /// 只有宿主在用时才等当前小批结束。未借出时不往等待直方图里添样本。
    /// Wait only for an active batch. No wait sample when the host was not lent.
    pub(crate) fn recall(&mut self, master_host: &mut Box<DirectorHost>) -> Option<Duration> {
        if !self.lent {
            return None;
        }
        let started = Instant::now();
        self.handoff.recall.store(true, Ordering::SeqCst);
        let host = {
            let mut guard = self.handoff.lock();
            while matches!(*guard, Slot::Held) {
                guard = self
                    .handoff
                    .returned
                    .wait(guard)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
            }
            match std::mem::replace(&mut *guard, Slot::Idle) {
                Slot::Offered(host) | Slot::Returned(host) => host,
                _ => unreachable!("a lent host must be held or in the slot"),
            }
        };
        let waited = started.elapsed();
        // `master_host` 现在是占位宿主；换回真宿主，占位宿主存回控制器。
        // `master_host` is now the placeholder; swap the real host back and
        // keep the placeholder in the controller.
        let mut placeholder = host;
        std::mem::swap(master_host, &mut placeholder);
        self.placeholder = Some(placeholder);
        self.lent = false;
        Some(waited)
    }

    /// 从交接槽取出一份宿主（借出还没被取走、或已归还），供关服时把真宿主换回来。
    /// Take a host out of the slot (still offered, or returned) so shutdown can
    /// swap the real host back.
    fn take_host_from_slot(&self) -> Option<Box<DirectorHost>> {
        let mut guard = self.handoff.lock();
        match std::mem::replace(&mut *guard, Slot::Idle) {
            Slot::Offered(host) | Slot::Returned(host) => Some(host),
            other => {
                *guard = other;
                None
            }
        }
    }

    /// 关服：先置停止标志并 `unpark`、`join` Director 线程，之后如果还借着就把
    /// 宿主换回来，让世界线程原样走现有的 `DirectorHost::shutdown`。可重复调用。
    ///
    /// Shutdown: set stop + `unpark` + `join` the Director thread, then swap the
    /// host back if still lent so the world thread can run the existing
    /// `DirectorHost::shutdown`. Idempotent.
    pub(crate) fn stop(&mut self, master_host: &mut Box<DirectorHost>) {
        self.handoff.stop.store(true, Ordering::SeqCst);
        self.handoff.unpark_director();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
        if self.lent {
            if let Some(mut placeholder) = self.take_host_from_slot() {
                std::mem::swap(master_host, &mut placeholder);
                self.placeholder = Some(placeholder);
            }
            self.lent = false;
        }
    }

    /// Director 线程 panic 了没有（世界线程下一刻开头按 R12 走关服）。
    /// Whether the Director thread panicked (world thread shuts down via R12).
    pub(crate) fn failed(&self) -> bool {
        self.handoff.failed.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use mc_bamboo_world::director::DirectorConfig;

    use super::*;

    /// 线程已退出、宿主还留在 `Offered`（没被取走）时，`recall` 不能等
    /// `Condvar`——没有线程会再归还 / notify。修复前会永久卡死；用一个带超时的
    /// 线程证明 `recall` 立刻返回并把真宿主换回来。
    ///
    /// With the thread gone and the host still `Offered` (never taken), `recall`
    /// must not wait on the `Condvar`: no thread will return / notify again.
    /// Before the fix this hung forever; a timeout-bounded thread proves
    /// `recall` returns at once and swaps the real host back.
    #[test]
    fn recall_takes_an_offered_host_when_the_thread_is_gone() {
        let handoff = Arc::new(Handoff::new());
        handoff.failed.store(true, Ordering::SeqCst);
        // 真宿主进 Offered，没有线程来取。
        // A real host sits in Offered with no taker.
        *handoff.lock() = Slot::Offered(Box::new(DirectorHost::new(DirectorConfig::default())));
        let mut runtime = DirectorRuntime {
            handoff: Arc::clone(&handoff),
            placeholder: Some(Box::new(DirectorHost::placeholder())),
            join: None,
            lent: true,
        };
        let mut master_host = Box::new(DirectorHost::placeholder());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let waited = runtime.recall(&mut master_host);
            let _ = tx.send((master_host.is_placeholder(), runtime.lent, waited));
        });
        let (is_placeholder, lent, _waited) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("recall must not wait on the Condvar when the thread is gone");
        assert!(!is_placeholder, "the offered real host was taken back");
        assert!(!lent, "the runtime is no longer lent");
        assert!(matches!(*handoff.lock(), Slot::Idle));
    }

    /// Director 线程还活着、只是还没醒来取走宿主：`recall` 不等它醒来，直接把 `Offered`
    /// 的宿主取回。改前要等线程排上、取走再还回来，没有线程时就一直等。
    ///
    /// The Director thread is alive but has not woken up to take the host: `recall`
    /// does not wait for it and takes the `Offered` host back directly. Before, it
    /// waited for the thread to get scheduled, take it and return it, and with no
    /// thread it waited forever.
    #[test]
    fn recall_takes_an_untaken_host_without_waiting_for_the_thread() {
        let handoff = Arc::new(Handoff::new());
        *handoff.lock() = Slot::Offered(Box::new(DirectorHost::new(DirectorConfig::default())));
        let mut runtime = DirectorRuntime {
            handoff: Arc::clone(&handoff),
            placeholder: Some(Box::new(DirectorHost::placeholder())),
            join: None,
            lent: true,
        };
        assert!(!runtime.thread_gone());
        let mut master_host = Box::new(DirectorHost::placeholder());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let waited = runtime.recall(&mut master_host);
            let _ = tx.send((master_host.is_placeholder(), runtime.lent, waited));
        });
        let (is_placeholder, lent, waited) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("recall must not wait for a thread that has not taken the host");
        assert!(!is_placeholder, "the offered real host was taken back");
        assert!(!lent, "the runtime is no longer lent");
        assert!(
            waited.is_some(),
            "a recall of a lent host is still a recall"
        );
        assert!(matches!(*handoff.lock(), Slot::Idle));
    }

    #[test]
    fn an_idle_host_can_resume_on_a_reply_or_be_recalled_without_a_wake() {
        let handoff = Arc::new(Handoff::new());
        let mut runtime = DirectorRuntime {
            handoff: Arc::clone(&handoff),
            placeholder: Some(Box::new(DirectorHost::placeholder())),
            join: None,
            lent: false,
        };
        let mut host = Box::new(DirectorHost::new(DirectorConfig::default()));
        let original = std::ptr::from_ref(&*host);
        runtime.lend(&mut host);
        drive_offered(&handoff);
        assert!(matches!(*handoff.lock(), Slot::Offered(_)));

        // 同一借出窗口里再醒一次，仍能拿走这份宿主。
        // A second wake in this lend can still pick up the same host.
        handoff.recall.store(true, Ordering::SeqCst);
        drive_offered(&handoff);
        assert!(matches!(*handoff.lock(), Slot::Returned(_)));
        runtime.recall(&mut host).unwrap();

        runtime.lend(&mut host);
        drive_offered(&handoff);
        assert!(matches!(*handoff.lock(), Slot::Offered(_)));
        runtime.recall(&mut host).unwrap();
        assert_eq!(std::ptr::from_ref(&*host), original);
        assert!(matches!(*handoff.lock(), Slot::Idle));
    }

    /// 真线程：借出后立刻收回，线程有时来不及取走、有时正拿着，反复多次每次都换回真宿主；
    /// 被跳过的那次醒来看到空槽接着睡，之后照常能借能收，最后能停。
    ///
    /// A live thread: lend and recall at once, many times, with the thread sometimes too
    /// late to take the host and sometimes holding it; every recall swaps the real host
    /// back, a wake-up that finds the slot taken back parks again, lending and recalling
    /// keep working, and the thread stops at the end.
    #[test]
    fn lending_and_recalling_at_once_keeps_working_with_a_live_thread() {
        let mut master_host = Box::new(DirectorHost::new(DirectorConfig::default()));
        let mut runtime = DirectorRuntime::start(&mut master_host).expect("thread starts");
        for round in 0..2000 {
            runtime.lend(&mut master_host);
            assert!(master_host.is_placeholder(), "round {round}: lent");
            if round % 7 == 0 {
                std::thread::yield_now();
            }
            assert!(runtime.recall(&mut master_host).is_some());
            assert!(!master_host.is_placeholder(), "round {round}: recalled");
        }
        assert!(!runtime.failed());
        runtime.stop(&mut master_host);
        assert!(!master_host.is_placeholder());
    }
}
