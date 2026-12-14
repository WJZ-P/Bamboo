//! 按「当前在做什么」拆开记时间和分配的测量钩子，只给生成流水线的基准用。
//!
//! 没开 `scope-profile` 特性时全部是空操作：[`scope`] 返回零大小的守卫，调用点不求值、
//! 不碰线程本地状态，生成结果和耗时都不变。开了以后每条线程维护一个作用域栈，
//! 时间按**独占**口径记（进入子作用域时停掉父作用域的表），分配由基准自己的全局
//! 分配器调 [`note_alloc`] 记到当前最内层作用域。各线程的数字汇总到进程级原子量。
//!
//! Measurement hooks that split time and allocations by "what is running", used only
//! by the generation pipeline benchmark. Without the `scope-profile` feature everything
//! is a no-op: [`scope`] returns a zero-sized guard and call sites touch no thread-local
//! state, so results and timings are unchanged. With it, each thread keeps a scope stack,
//! time is recorded **exclusively** (a child scope stops its parent's clock) and the
//! benchmark's global allocator reports to the innermost scope through [`note_alloc`].
//! Per-thread numbers aggregate into process-wide atomics.

/// 一个作用域累计的数字。
///
/// The accumulated numbers of one scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeRow {
    /// 作用域名字。 The scope name.
    pub name: String,
    /// 进入次数。 Times entered.
    pub calls: u64,
    /// 独占墙钟纳秒（含被别的进程抢走的时间）。
    /// Exclusive wall-clock nanoseconds (including time lost to preemption).
    pub nanos: u64,
    /// 独占退休指令数。只有安装了计数器的线程参与。
    /// Exclusive retired instructions on threads with a counter installed.
    pub instructions: u64,
    /// 分配次数（`alloc` / `alloc_zeroed` / `realloc` 各算一次）。
    /// Allocation calls (`alloc`, `alloc_zeroed` and `realloc` each count once).
    pub allocs: u64,
    /// 分配的字节数（`realloc` 记新大小）。
    /// Bytes requested (`realloc` counts the new size).
    pub bytes: u64,
}

#[cfg(feature = "scope-profile")]
mod imp {
    use std::{
        cell::{Cell, RefCell},
        collections::HashMap,
        sync::{
            Mutex,
            atomic::{AtomicBool, AtomicU64, Ordering},
        },
        time::Instant,
    };

    use super::ScopeRow;

    const MAX_SCOPES: usize = 512;
    const MAX_DEPTH: usize = 64;

    struct Counters {
        calls: AtomicU64,
        nanos: AtomicU64,
        instructions: AtomicU64,
        allocs: AtomicU64,
        bytes: AtomicU64,
    }

    static ENABLED: AtomicBool = AtomicBool::new(false);
    static COUNTERS: [Counters; MAX_SCOPES] = [const {
        Counters {
            calls: AtomicU64::new(0),
            nanos: AtomicU64::new(0),
            instructions: AtomicU64::new(0),
            allocs: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
        }
    }; MAX_SCOPES];
    /// 下标 0 固定是「没有作用域」。
    /// Index 0 is always "no scope".
    static NAMES: Mutex<Vec<String>> = Mutex::new(Vec::new());

    thread_local! {
        /// 当前最内层作用域；分配器只读这一个 `Cell`，不会重入别的线程本地状态。
        /// The innermost scope; the allocator reads only this `Cell`.
        static CURRENT: Cell<u16> = const { Cell::new(0) };
        static INSTRUCTIONS: Cell<Option<fn() -> u64>> = const { Cell::new(None) };
        static PREVIOUS: Cell<u64> = const { Cell::new(0) };
        static SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
        /// 每层记 `(外层作用域, 本层序号)`；序号让晚丢的守卫认得出自己那层还在不在。
        /// Each level keeps `(enclosing scope, serial)`; the serial lets a guard
        /// dropped late tell whether its level is still there.
        static STACK: RefCell<Vec<(u16, u64)>> = const { RefCell::new(Vec::new()) };
        static SERIAL: Cell<u64> = const { Cell::new(0) };
        /// [`phase`] 当前开着的那个作用域。
        /// The scope [`phase`] currently holds open.
        static PHASE: RefCell<Option<Scope>> = const { RefCell::new(None) };
        static NAME_BUFFER: RefCell<String> = const { RefCell::new(String::new()) };
        /// [`set_thread_prefix`] 给这条线程定的名字前缀。
        /// The name prefix [`set_thread_prefix`] gave this thread.
        static THREAD_PREFIX: Cell<Option<&'static str>> = const { Cell::new(None) };
        static IDS: RefCell<HashMap<String, u16>> = RefCell::new(HashMap::new());
    }

    fn id_of(name: &str) -> u16 {
        IDS.with(|ids| {
            if let Some(&id) = ids.borrow().get(name) {
                return id;
            }
            let id = {
                let mut names = NAMES.lock().unwrap_or_else(|error| error.into_inner());
                if names.is_empty() {
                    names.push("(no scope)".to_owned());
                }
                match names.iter().position(|known| known == name) {
                    Some(index) => index as u16,
                    None if names.len() < MAX_SCOPES => {
                        names.push(name.to_owned());
                        (names.len() - 1) as u16
                    }
                    None => 0,
                }
            };
            ids.borrow_mut().insert(name.to_owned(), id);
            id
        })
    }

    /// 给当前线程安装单调计数器。进程计数器只适用于单线程基准。
    /// Install a monotonic counter on this thread. Process counters require a single-threaded run.
    pub fn set_instruction_counter(counter: Option<fn() -> u64>) {
        INSTRUCTIONS.set(counter);
        PREVIOUS.set(counter.map_or(0, |read| read()));
    }

    fn charge(now: Instant) {
        let current = CURRENT.with(Cell::get);
        if let Some(read) = INSTRUCTIONS.get() {
            let count = read();
            let delta = count.saturating_sub(PREVIOUS.replace(count));
            COUNTERS[usize::from(current)]
                .instructions
                .fetch_add(delta, Ordering::Relaxed);
        }
        if let Some(since) = SINCE.with(|since| since.replace(Some(now))) {
            let nanos = now.duration_since(since).as_nanos() as u64;
            COUNTERS[usize::from(current)]
                .nanos
                .fetch_add(nanos, Ordering::Relaxed);
        }
    }

    /// 作用域守卫；丢掉时回到外层作用域。
    /// A scope guard; dropping it returns to the enclosing scope.
    pub struct Scope {
        /// 入栈后的深度；0 表示没记。
        /// Stack depth after the push; 0 means not recording.
        depth: usize,
        serial: u64,
    }

    impl Drop for Scope {
        fn drop(&mut self) {
            if self.depth == 0 {
                return;
            }
            // 外层守卫先丢时这一层已经被截掉，什么都不做。
            // If an enclosing guard dropped first, this level is already gone.
            let parent = STACK.with(|stack| {
                let mut stack = stack.borrow_mut();
                let &(parent, serial) = stack.get(self.depth - 1)?;
                if serial != self.serial {
                    return None;
                }
                stack.truncate(self.depth - 1);
                Some(parent)
            });
            if let Some(parent) = parent {
                charge(Instant::now());
                CURRENT.with(|current| current.set(parent));
            }
        }
    }

    const OFF: Scope = Scope {
        depth: 0,
        serial: 0,
    };

    /// 进入名为 `name` 的作用域。
    /// Enter the scope called `name`.
    pub fn scope(name: &str) -> Scope {
        if !ENABLED.load(Ordering::Relaxed) {
            return OFF;
        }
        if let Some(prefix) = THREAD_PREFIX.with(Cell::get) {
            return scope_with_prefix(prefix, name);
        }
        enter(id_of(name))
    }

    /// 给这条线程以后进入的 [`scope`] 名字都加上前缀（`None` 取消），同一段代码在
    /// 不同线程上跑时分开记。
    /// Prefix every later [`scope`] name on this thread (`None` clears it), so the
    /// same code running on different threads is counted apart.
    pub fn set_thread_prefix(prefix: Option<&'static str>) {
        THREAD_PREFIX.with(|cell| cell.set(prefix));
    }

    /// 进入名为 `prefix` + `name` 的作用域；名字拼在线程本地的缓冲里，热了以后不分配。
    /// Enter the scope called `prefix` + `name`; the name is built in a thread-local
    /// buffer, so no allocation once warm.
    pub fn scope_with_prefix(prefix: &str, name: &str) -> Scope {
        if !ENABLED.load(Ordering::Relaxed) {
            return OFF;
        }
        let id = NAME_BUFFER.with(|buffer| {
            let mut buffer = buffer.borrow_mut();
            buffer.clear();
            buffer.push_str(prefix);
            buffer.push_str(name);
            id_of(&buffer)
        });
        enter(id)
    }

    fn enter(id: u16) -> Scope {
        let serial = SERIAL.with(|serial| {
            let next = serial.get() + 1;
            serial.set(next);
            next
        });
        let depth = STACK.with(|stack| {
            let mut stack = stack.borrow_mut();
            if stack.len() >= MAX_DEPTH {
                return 0;
            }
            stack.push((CURRENT.with(Cell::get), serial));
            stack.len()
        });
        if depth == 0 {
            return OFF;
        }
        charge(Instant::now());
        CURRENT.with(|current| current.set(id));
        COUNTERS[usize::from(id)]
            .calls
            .fetch_add(1, Ordering::Relaxed);
        Scope { depth, serial }
    }

    /// 顺序切换的阶段：关掉上一个由本函数打开的作用域，`Some` 时再打开新的。
    /// 给 `perf::mark` / `perf::pause` 这种「到这里换下一段」的调用点用。
    ///
    /// Sequential phases: close the scope this function opened last and, for
    /// `Some`, open the next. For call sites shaped like `perf::mark` /
    /// `perf::pause` ("the next part starts here").
    pub fn phase(name: Option<&str>) {
        if !ENABLED.load(Ordering::Relaxed) {
            return;
        }
        let previous = PHASE.with(|phase| phase.borrow_mut().take());
        drop(previous);
        if let Some(name) = name {
            let next = scope(name);
            PHASE.with(|phase| *phase.borrow_mut() = Some(next));
        }
    }

    /// 全局分配器的回调：把一次分配记到当前作用域。
    /// The global allocator's callback: charge one allocation to the current scope.
    #[inline]
    pub fn note_alloc(size: usize) {
        if !ENABLED.load(Ordering::Relaxed) {
            return;
        }
        // 线程收尾时线程本地已经析构，记到 0 号。
        // Thread-locals are gone during thread teardown; charge scope 0 then.
        let current = CURRENT.try_with(Cell::get).unwrap_or(0);
        let counters = &COUNTERS[usize::from(current)];
        counters.allocs.fetch_add(1, Ordering::Relaxed);
        counters.bytes.fetch_add(size as u64, Ordering::Relaxed);
    }

    /// 清零并打开。
    /// Reset every counter and turn recording on.
    pub fn reset() {
        for counters in &COUNTERS {
            counters.calls.store(0, Ordering::Relaxed);
            counters.nanos.store(0, Ordering::Relaxed);
            counters.instructions.store(0, Ordering::Relaxed);
            counters.allocs.store(0, Ordering::Relaxed);
            counters.bytes.store(0, Ordering::Relaxed);
        }
        SINCE.set(None);
        set_instruction_counter(INSTRUCTIONS.get());
        ENABLED.store(true, Ordering::Relaxed);
    }

    /// 关闭记录。
    /// Turn recording off.
    pub fn disable() {
        ENABLED.store(false, Ordering::Relaxed);
    }

    /// 读一份累计快照，只含有数字的作用域。
    /// Read the accumulated snapshot, scopes with numbers only.
    pub fn snapshot() -> Vec<ScopeRow> {
        let names = NAMES
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone();
        let mut rows = Vec::new();
        for (index, counters) in COUNTERS.iter().enumerate() {
            let row = ScopeRow {
                name: names
                    .get(index)
                    .cloned()
                    .unwrap_or_else(|| "(no scope)".to_owned()),
                calls: counters.calls.load(Ordering::Relaxed),
                nanos: counters.nanos.load(Ordering::Relaxed),
                instructions: counters.instructions.load(Ordering::Relaxed),
                allocs: counters.allocs.load(Ordering::Relaxed),
                bytes: counters.bytes.load(Ordering::Relaxed),
            };
            if row.calls != 0 || row.nanos != 0 || row.allocs != 0 {
                rows.push(row);
            }
        }
        rows
    }
}

#[cfg(not(feature = "scope-profile"))]
mod imp {
    use super::ScopeRow;

    /// 没开特性时的零大小守卫。
    /// The zero-sized guard of builds without the feature.
    pub struct Scope;

    // 空的 `Drop`：调用点可以和开了特性时一样显式 `drop` 守卫，编译后什么都不剩。
    // An empty `Drop` lets call sites `drop` the guard explicitly, as they do with
    // the feature on; nothing remains after compilation.
    impl Drop for Scope {
        #[inline(always)]
        fn drop(&mut self) {}
    }

    /// 空操作。 No-op.
    #[inline(always)]
    pub fn scope(_name: &str) -> Scope {
        Scope
    }

    /// 空操作。 No-op.
    #[inline(always)]
    pub fn scope_with_prefix(_prefix: &str, _name: &str) -> Scope {
        Scope
    }

    /// 空操作。 No-op.
    #[inline(always)]
    pub fn phase(_name: Option<&str>) {}

    /// 空操作。 No-op.
    #[inline(always)]
    pub fn set_thread_prefix(_prefix: Option<&'static str>) {}

    /// 空操作。 No-op.
    #[inline(always)]
    pub fn note_alloc(_size: usize) {}

    /// 空操作。 No-op.
    pub fn reset() {}

    /// 空操作。 No-op.
    pub fn disable() {}

    /// 恒为空。 Always empty.
    pub fn snapshot() -> Vec<ScopeRow> {
        Vec::new()
    }
}

#[cfg(feature = "scope-profile")]
pub use imp::set_instruction_counter;

pub use imp::{
    Scope, disable, note_alloc, phase, reset, scope, scope_with_prefix, set_thread_prefix, snapshot,
};

#[cfg(all(test, feature = "scope-profile"))]
mod tests {
    use super::*;

    fn row(name: &str) -> Option<ScopeRow> {
        snapshot().into_iter().find(|row| row.name == name)
    }

    /// 嵌套、带前缀的名字、分配归属和「外层守卫先丢」都记到对的作用域上。
    /// 计数器是进程级的，所以整套断言放在一个用例里，名字也只在这里用。
    ///
    /// Nesting, prefixed names, allocation attribution and "outer guard dropped
    /// first" all land on the right scope. Counters are process-wide, so every
    /// assertion lives in this one test and the names are used nowhere else.
    #[test]
    fn scopes_record_calls_allocations_and_survive_out_of_order_drops() {
        thread_local! {
            static TICKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        }
        set_instruction_counter(Some(|| TICKS.get()));
        reset();
        {
            let _outer = scope("test.outer");
            note_alloc(10);
            TICKS.set(13);
            {
                let _inner = scope_with_prefix("test.", "inner");
                note_alloc(7);
                note_alloc(5);
                TICKS.set(21);
            }
            // 回到外层以后的分配又记在外层上。
            // Allocations after the inner scope ends belong to the outer one again.
            note_alloc(1);
            TICKS.set(24);
        }
        let outer = row("test.outer").expect("outer scope recorded");
        assert_eq!((outer.calls, outer.allocs, outer.bytes), (1, 2, 11));
        let inner = row("test.inner").expect("inner scope recorded");
        assert_eq!((inner.calls, inner.allocs, inner.bytes), (1, 2, 12));

        assert_eq!((outer.instructions, inner.instructions), (16, 8));
        set_instruction_counter(None);

        // 外层先丢：里层的守卫晚丢时不能把别的层截掉。
        // Outer dropped first: the inner guard dropped late must not pop anything else.
        let first = scope("test.first");
        let second = scope("test.second");
        drop(first);
        let third = scope("test.third");
        drop(second);
        note_alloc(3);
        drop(third);
        let third = row("test.third").expect("third scope recorded");
        assert_eq!((third.calls, third.allocs, third.bytes), (1, 1, 3));

        // 顺序阶段：切到下一个名字时上一个自动结束。
        // Sequential phases: switching to the next name ends the previous one.
        phase(Some("test.phase_a"));
        note_alloc(2);
        phase(Some("test.phase_b"));
        note_alloc(4);
        phase(None);
        assert_eq!(row("test.phase_a").map(|row| row.bytes), Some(2));
        assert_eq!(row("test.phase_b").map(|row| row.bytes), Some(4));

        disable();
        let _off = scope("test.off");
        assert!(row("test.off").is_none());
    }
}
