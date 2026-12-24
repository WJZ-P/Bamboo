//! 读不加锁的共享数据：读的人拿到的那一份在他用完之前一直在，写的人换上新的一份。
//! Shared data read without locks: a reader's version stays while in use, and writers put a new one
//! in its place.
use crate::instance::{SHARDS, shard};
use std::{
    ops::Deref,
    ptr,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicPtr, AtomicUsize, Ordering::SeqCst},
    },
};

/// 分开计数，各岛同时读不会抢同一条缓存行。
/// Counted apart, so islands reading at once do not fight over a cache line.
#[repr(align(128))]
#[derive(Default)]
struct Count(AtomicUsize);

pub(super) struct Rcu<T> {
    now: AtomicPtr<T>,
    readers: [Count; SHARDS],
    /// 换下来、说不准还有没有人在读的。 / Replaced versions someone may still be reading.
    old: Mutex<Vec<*mut T>>,
}
// 值在线程之间共享，也会在换下它的线程上析构。
// Values are shared between threads and dropped on whichever replaces them.
unsafe impl<T: Send + Sync> Send for Rcu<T> {}
unsafe impl<T: Send + Sync> Sync for Rcu<T> {}

impl<T> Rcu<T> {
    pub(super) fn new(value: T) -> Self {
        Self {
            now: AtomicPtr::new(Box::into_raw(Box::new(value))),
            readers: Default::default(),
            old: Mutex::default(),
        }
    }
    pub(super) fn read(&self) -> Lease<'_, T> {
        let count = &self.readers[shard()].0;
        // 先登记再读指针；写的人先换指针再看登记，两边总有一边看得见另一边。
        // Count first, then read the pointer; writers do the reverse, so one side sees the other.
        count.fetch_add(1, SeqCst);
        let value = unsafe { &*self.now.load(SeqCst) };
        Lease { value, count }
    }
    /// 写的人自己排队，这里不管先后。 / Writers take turns on their own.
    pub(super) fn replace(&self, value: T) {
        let old = self.now.swap(Box::into_raw(Box::new(value)), SeqCst);
        let free = {
            let mut all = self.old.lock().unwrap_or_else(PoisonError::into_inner);
            all.push(old);
            // 换下来之后每一片都空过一次，就没有人还拿着旧的。
            // Once every shard was empty after the swap, nobody still holds an old version.
            let quiet = |count: &Count| {
                (0..64).any(|_| {
                    std::hint::spin_loop();
                    count.0.load(SeqCst) == 0
                })
            };
            match self.readers.iter().all(quiet) {
                true => std::mem::take(&mut *all),
                // 有人正读着就留到下一次。 / Someone is reading; try again next time.
                false => Vec::new(),
            }
        };
        for old in free {
            drop(unsafe { Box::from_raw(old) });
        }
    }
}
impl<T> Drop for Rcu<T> {
    fn drop(&mut self) {
        let old = self.old.get_mut().unwrap_or_else(PoisonError::into_inner);
        old.push(*self.now.get_mut());
        for old in old.drain(..) {
            drop(unsafe { Box::from_raw(old) });
        }
    }
}

pub(super) struct Lease<'a, T> {
    value: &'a T,
    count: &'a AtomicUsize,
}
impl<T> Deref for Lease<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        self.value
    }
}
impl<T> Drop for Lease<'_, T> {
    fn drop(&mut self) {
        self.count.fetch_sub(1, SeqCst);
    }
}

/// 很少换、换下来的一直留着的数据，借出去的引用因此不用还：配置和文案用它。
/// For what is rarely replaced: old versions are kept, so references need no returning. Settings and
/// messages use it.
pub(super) struct Shelf<T> {
    now: AtomicPtr<T>,
    all: Mutex<Vec<*mut T>>,
}
unsafe impl<T: Send + Sync> Send for Shelf<T> {}
unsafe impl<T: Send + Sync> Sync for Shelf<T> {}
impl<T> Shelf<T> {
    pub(super) fn new(value: T) -> Self {
        let shelf = Self {
            now: AtomicPtr::new(ptr::null_mut()),
            all: Mutex::default(),
        };
        shelf.replace(value);
        shelf
    }
    pub(super) fn get(&self) -> &T {
        unsafe { &*self.now.load(SeqCst) }
    }
    pub(super) fn replace(&self, value: T) {
        let next = Box::into_raw(Box::new(value));
        let mut all = self.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(next);
        self.now.store(next, SeqCst);
    }
}
impl<T> Drop for Shelf<T> {
    fn drop(&mut self) {
        let all = self.all.get_mut().unwrap_or_else(PoisonError::into_inner);
        for old in all.drain(..) {
            drop(unsafe { Box::from_raw(old) });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::Arc, thread};

    /// 八条线程一直读，一条线程一直换：读到的总是完整的一份，最后每一份恰好析构一次。
    /// Eight threads read while one replaces: every version read is whole, and each is dropped
    /// exactly once.
    #[test]
    fn readers_always_hold_a_whole_version() {
        struct Version(u64, u64, Arc<AtomicUsize>);
        impl Drop for Version {
            fn drop(&mut self) {
                assert_eq!(std::mem::replace(&mut self.1, u64::MAX), self.0);
                self.2.fetch_add(1, SeqCst);
            }
        }
        let dropped = Arc::new(AtomicUsize::new(0));
        let make = |n| Version(n, n, dropped.clone());
        let shared = Rcu::new(make(0));
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    let mut last = 0;
                    while last < 2000 {
                        let held = shared.read();
                        assert_eq!(held.0, held.1);
                        assert!(held.0 >= last);
                        last = held.0;
                    }
                });
            }
            for n in 1..=2000 {
                shared.replace(make(n));
            }
        });
        // 没人读的时候换一次，攒下的全都放掉。 / With nobody reading, one more frees the backlog.
        shared.replace(make(2001));
        assert_eq!(dropped.load(SeqCst), 2001);
        drop(shared);
        assert_eq!(dropped.load(SeqCst), 2002);
    }
}
