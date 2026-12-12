//! 测试用的计数分配器：数一段代码在**当前线程**上向分配器要了几次内存。
//!
//! 只在这个 crate 的单元测试程序里是全局分配器；计数按线程记，别的测试线程同时在分配
//! 也不影响结果。独立运行的基准还能开启全进程计数。
//!
//! A counting allocator for tests: how often a piece of code asks the allocator for
//! memory **on the current thread**.
//!
//! It is the global allocator of this crate's unit-test binary only; counts are per
//! thread, so other test threads allocating at the same time do not disturb a result.
//! Isolated benchmarks can also count allocations across all threads.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed},
};

struct Counting;

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<u64> = const { Cell::new(0) };
}

static MEASURING: AtomicBool = AtomicBool::new(false);
static TOTAL: AtomicU64 = AtomicU64::new(0);

/// 仅限单独运行的多线程基准。 / Only for isolated multi-thread benchmarks.
pub(crate) fn process_allocations(f: impl FnOnce()) -> u64 {
    TOTAL.store(0, Relaxed);
    MEASURING.store(true, Relaxed);
    f();
    MEASURING.store(false, Relaxed);
    TOTAL.load(Relaxed)
}

/// 记一次。线程正在退出、线程局部已经没了的时候什么都不做。
///
/// Count one. Does nothing while the thread is exiting and its thread locals are gone.
fn note() {
    if MEASURING.load(Relaxed) {
        TOTAL.fetch_add(1, Relaxed);
    }
    if ACTIVE.try_with(Cell::get).unwrap_or(false) {
        let _ = COUNT.try_with(|count| count.set(count.get() + 1));
    }
}

// SAFETY: 每个方法都把同样的参数原样交给 `System`，只是先记一次数；`note` 不分配
// （两个 `Cell` 都是 const 初始化、没有析构）。
// SAFETY: every method hands the same arguments on to `System` after counting once;
// `note` does not allocate (both `Cell`s are const-initialized and have no destructor).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note();
        // SAFETY: 调用方保证了 `GlobalAlloc::alloc` 的前提。
        // SAFETY: the caller upholds the contract of `GlobalAlloc::alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: `pointer` 来自上面这几个方法，也就是来自 `System`。
        // SAFETY: `pointer` came from the methods here, that is, from `System`.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note();
        // SAFETY: 同 `alloc`。
        // SAFETY: as for `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        note();
        // SAFETY: `pointer` 来自 `System`，其余前提由调用方保证。
        // SAFETY: `pointer` came from `System`; the caller upholds the rest.
        unsafe { System.realloc(pointer, layout, size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// 跑 `f`，返回它的结果和这个线程在里面分配（含扩容）的次数。
///
/// Run `f` and return its result with the number of allocations (growth included) this
/// thread made inside it.
pub(crate) fn allocations<T>(f: impl FnOnce() -> T) -> (T, u64) {
    let outer = ACTIVE.with(|active| active.replace(true));
    let before = COUNT.with(Cell::get);
    let result = f();
    let count = COUNT.with(Cell::get) - before;
    ACTIVE.with(|active| active.set(outer));
    (result, count)
}
