//! 测试用的计数分配器：数一段代码在**当前线程**上向分配器要了几次内存。
//!
//! 只在这个 crate 的单元测试程序里是全局分配器；计数按线程记，别的测试线程同时在分配
//! 也不影响结果。没有在数的时候只读计数开关。
//!
//! A counting allocator for tests: how often a piece of code asks the allocator for
//! memory **on the current thread**.
//!
//! It is the global allocator of this crate's unit-test binary only; counts are per
//! thread, so other test threads allocating at the same time do not disturb a result.
//! While nothing is being counted it only reads the flags.

use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
};

struct Counting;

static PROCESS_ACTIVE: AtomicBool = AtomicBool::new(false);
static PROCESS_COUNT: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static ACTIVE: Cell<bool> = const { Cell::new(false) };
    static COUNT: Cell<u64> = const { Cell::new(0) };
    static BYTES: Cell<u64> = const { Cell::new(0) };
}

/// 记一次。线程正在退出、线程局部已经没了的时候什么都不做。
///
/// Count one. Does nothing while the thread is exiting and its thread locals are gone.
fn note(size: usize) {
    if PROCESS_ACTIVE.load(Ordering::Relaxed) {
        PROCESS_COUNT.fetch_add(1, Ordering::Relaxed);
    }
    if ACTIVE.try_with(Cell::get).unwrap_or(false) {
        let _ = COUNT.try_with(|count| count.set(count.get() + 1));
        let _ = BYTES.try_with(|bytes| bytes.set(bytes.get() + size as u64));
    }
}

// SAFETY: 每个方法都把同样的参数原样交给 `System`，只是先记一次数；`note` 不分配
// （几个 `Cell` 都是 const 初始化、没有析构）。
// SAFETY: every method hands the same arguments on to `System` after counting once;
// `note` does not allocate (the `Cell`s are const-initialized and have no destructor).
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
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
        note(layout.size());
        // SAFETY: 同 `alloc`。
        // SAFETY: as for `alloc`.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        note(size);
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

/// 同 [`allocations`]，另外返回要了多少字节（扩容按新大小算）。
///
/// Like [`allocations`], also returning the bytes asked for (growth counts its new size).
pub(crate) fn allocated<T>(f: impl FnOnce() -> T) -> (T, u64, u64) {
    let before = BYTES.with(Cell::get);
    let (result, count) = allocations(f);
    (result, count, BYTES.with(Cell::get) - before)
}

/// 单独跑跨线程基准时，连后台工作线程一起计数。闭包返回前须等所有任务完成。
/// Count background workers too in an isolated benchmark. Join all jobs before returning.
pub(crate) fn all_threads(f: impl FnOnce()) -> u64 {
    struct Stop;
    impl Drop for Stop {
        fn drop(&mut self) {
            PROCESS_ACTIVE.store(false, Ordering::Relaxed);
        }
    }

    assert!(!PROCESS_ACTIVE.swap(true, Ordering::Relaxed));
    let _stop = Stop;
    let before = PROCESS_COUNT.load(Ordering::Relaxed);
    f();
    PROCESS_COUNT.load(Ordering::Relaxed) - before
}
