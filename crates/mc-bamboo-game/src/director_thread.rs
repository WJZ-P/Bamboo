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
//! | `Box<DirectorHost>`（真宿主） | 借出前归世界线程，借出后归 Director 线程，收回后又归世界线程 | 靠交接槽的 `Idle → Offered → Held → Returned → Idle` 转移；同一时刻只有一方拿得到 `Box`，没有互斥量包着宿主本身 |
//! | 占位宿主 `Box<DirectorHost>` | 世界线程 | 借出时和 `Master::host` 交换指针，窗口里占着 `Master::host`；调试构建断言宿主入口不会在它上面被调用 |
//! | 交接槽 `slot: Mutex<Slot>` | 两条线程 | 世界线程借出 / 取回、Director 线程取走 / 归还的那一下拿锁；宿主在手里时不拿 |
//! | `returned: Condvar` | 世界线程 | 收回时在上面等 `Slot::Returned`；Director 线程归还后 `notify_all` |
//! | `recall: AtomicBool` | 世界线程置、Director 线程读 | 世界线程借出时清 `false`、要收回时置 `true`；Director 线程每小批回执看一眼 |
//! | `stop: AtomicBool` | 世界线程置、Director 线程读 | 关服时置 `true` 并 `unpark`，Director 线程退出 |
//! | `failed: AtomicBool` | Director 线程置、世界线程读 | Director 线程 `catch_unwind` 接住 panic 后置位；世界线程下一刻开头按 R12 走关服 |
//! | `director_thread: OnceLock<Thread>` | 进程级（这一局） | 开局由世界线程写入 Director 线程的句柄；池 / IO 工作线程和世界线程借出 / 收回 / 关服时各 `unpark` 一次 |
//!
//! Cross-thread shared state (following island plan 5.5.6):
//!
//! | Thing | Owner | When it may be touched |
//! |---|---|---|
//! | `Box<DirectorHost>` (real host) | World thread before lend, Director thread during lend, world thread again after recall | Moved via the handoff slot `Idle → Offered → Held → Returned → Idle`; exactly one side holds the `Box` at a time, no mutex wraps the host |
//! | Placeholder `Box<DirectorHost>` | World thread | Swapped by pointer with `Master::host` on lend; holds `Master::host` during the window; debug builds assert no host entry point runs on it |
//! | `slot: Mutex<Slot>` | Both threads | Locked only when the world thread offers/takes back and the Director thread takes/returns; never while the host is held |
//! | `returned: Condvar` | World thread | Waited on for `Slot::Returned` at recall; Director thread `notify_all`s after returning |
//! | `recall: AtomicBool` | Set by world thread, read by Director thread | Cleared on lend, set on recall; Director thread checks it every small batch |
//! | `stop: AtomicBool` | Set by world thread, read by Director thread | Set with `unpark` at shutdown; Director thread exits |
//! | `failed: AtomicBool` | Set by Director thread, read by world thread | Set when `catch_unwind` catches a panic; world thread shuts down via R12 |
//! | `director_thread: OnceLock<Thread>` | Per run | World thread stores the Director thread handle at startup; pool/IO workers and lend/recall/shutdown each `unpark` once |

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
    /// 世界线程借出，真宿主放进槽等 Director 线程取走。
    /// The world thread lent it; the real host waits in the slot.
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

/// Director 线程主循环：`park` 等唤醒 → 从槽取宿主 → 一小批一小批 `async_pump`
/// → 收回 / 背压 / 没回执时留着宿主 `park` → 归还宿主 → 回到 `park`。
/// 对 `&mut DirectorHost` 的操作包在 `catch_unwind` 里，`Box` 留在闭包外。
///
/// Director thread loop: `park` → take the host → `async_pump` in small batches
/// → `park` (keeping the host) on recall / backpressure / no replies → return
/// the host → back to `park`. Operations on `&mut DirectorHost` are wrapped in
/// `catch_unwind` with the `Box` kept outside the closure.
fn director_loop(handoff: Arc<Handoff>) {
    loop {
        thread::park();
        if handoff.stop.load(Ordering::SeqCst) {
            break;
        }
        // 只认 `Offered`：别的态（含上一次归还后还没被取走的 `Returned`）放回，
        // 继续等下一次唤醒。取到后状态置 `Held`，宿主由本线程独占。
        // Only accept `Offered`; put any other state back (including a
        // `Returned` not yet taken) and wait. On take, set `Held`.
        let mut host = {
            let mut guard = handoff.lock();
            match std::mem::replace(&mut *guard, Slot::Held) {
                Slot::Offered(host) => host,
                other => {
                    *guard = other;
                    continue;
                }
            }
        };

        'hold: loop {
            if handoff.recall.load(Ordering::SeqCst) || handoff.stop.load(Ordering::SeqCst) {
                break 'hold;
            }
            if host.director_backpressure() {
                // 背压：停止 `async_pump`，留着宿主 `park`，等世界线程收回并重放。
                // Backpressure: stop pumping, keep the host, park, wait for
                // the world thread to recall and replay the ledger.
                thread::park();
                continue 'hold;
            }
            // `catch_unwind` 只包对 `&mut DirectorHost` 的操作，`Box` 在闭包外，
            // panic 之后仍能原样归还。
            // `catch_unwind` wraps only `&mut DirectorHost` work; the `Box`
            // stays outside so it can be returned after a panic.
            let pumped = catch_unwind(AssertUnwindSafe(|| host.async_pump(MAX_ASYNC_REPLIES)));
            match pumped {
                Ok(0) => {
                    // 没有回执：留着宿主 `park`，等池 / IO 回执或世界线程唤醒。
                    // No replies: keep the host, park, wake on a reply/recall.
                    thread::park();
                }
                Ok(_) => {}
                Err(_) => {
                    // panic：置失败标志，归还宿主，线程退出；世界线程走关服。
                    // Panic: set the failed flag, return the host, exit; the
                    // world thread shuts down.
                    handoff.failed.store(true, Ordering::SeqCst);
                    break 'hold;
                }
            }
        }

        // 把宿主放回交接槽并通知世界线程。
        // Put the host back into the slot and notify the world thread.
        {
            let mut guard = handoff.lock();
            *guard = Slot::Returned(host);
        }
        handoff.returned.notify_all();
        if handoff.stop.load(Ordering::SeqCst) || handoff.failed.load(Ordering::SeqCst) {
            break;
        }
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

    /// Director 线程已经失败或退出。此时再借出会让宿主停在 `Offered` 没人取，
    /// 收回在 `Condvar` 上等不到 `Returned`。
    /// The Director thread failed or exited. Lending again would leave the host
    /// in `Offered` with no taker, and recall would never see `Returned`.
    fn thread_gone(&self) -> bool {
        self.handoff.failed.load(Ordering::SeqCst)
            || self.join.as_ref().is_some_and(|join| join.is_finished())
    }

    /// 借出：和占位宿主交换指针，把真宿主放进交接槽，清收回标志并唤醒 Director 线程。
    /// 线程已失败 / 退出时不借（`recall` 会卡死），开关关着时整个方法不会被调用。
    ///
    /// Lend: swap pointers with the placeholder, put the real host in the slot,
    /// clear recall and wake the Director thread. Do not lend when the thread
    /// already failed / exited (recall would deadlock). Not called with the
    /// switch off (no controller on `World`).
    pub(crate) fn lend(&mut self, master_host: &mut Box<DirectorHost>) {
        debug_assert!(!self.lent, "the Director host is already lent");
        // 线程没了还借出：真宿主进 Offered 没有线程来取，下一刻的 recall 会
        // 永久等 Condvar。这一刻收尾后 World::run 刻间还会借一次（失败检查在
        // 下一刻开头），panic 落在 W2 窗口时正好走这条路径。
        // Lending to a dead thread leaves the host in Offered with no taker and
        // the next recall hangs on the Condvar. After a W2 panic the inter-tick
        // lend still runs before the next tick checks failed().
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

    /// 收回：置收回标志 → `unpark` → 在 `Condvar` 上等宿主回到交接槽 → 换回真宿主。
    /// 返回世界线程等的墙钟时间，由 `World` 记进剖析器。
    ///
    /// Recall: set the recall flag → `unpark` → wait on the `Condvar` for the
    /// host to return → swap the real host back. Returns the wall-clock wait for
    /// `World` to record in the profiler.
    pub(crate) fn recall(&mut self, master_host: &mut Box<DirectorHost>) -> Duration {
        if !self.lent {
            return Duration::ZERO;
        }
        let started = Instant::now();
        self.handoff.recall.store(true, Ordering::SeqCst);
        self.handoff.unpark_director();
        let host = {
            let mut guard = self.handoff.lock();
            loop {
                // 正常归还：Director 线程把宿主放回 `Returned` 后 `notify_all`。
                // Normal return: the Director thread put it back as `Returned`.
                if matches!(*guard, Slot::Returned(_)) {
                    match std::mem::replace(&mut *guard, Slot::Idle) {
                        Slot::Returned(host) => break host,
                        _ => unreachable!("just matched Returned"),
                    }
                }
                // 线程已退出、宿主还停在 `Offered`（没被取走）：直接取回，不能等
                // `Condvar`——没有线程会再归还 / notify。借出之后线程才退出的路径。
                // The thread is gone and the host is still `Offered` (never
                // taken): take it back directly; no thread will notify the
                // Condvar. Happens when the thread exits after a lend.
                if self.thread_gone() && matches!(*guard, Slot::Offered(_)) {
                    match std::mem::replace(&mut *guard, Slot::Idle) {
                        Slot::Offered(host) => break host,
                        _ => unreachable!("just matched Offered"),
                    }
                }
                guard = self
                    .handoff
                    .returned
                    .wait(guard)
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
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
        waited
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
}
