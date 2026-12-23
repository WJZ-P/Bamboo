//! 认得出是自己占着的锁：宿主函数会在同一个线程上嵌套触发事件，普通的锁这时会把整个岛卡死。
//! A lock that knows when this very thread holds it. Host functions may run events nested on the
//! same thread, where a plain lock would hang the whole island.
use std::{
    ops::{Deref, DerefMut},
    sync::{
        Mutex, MutexGuard, TryLockError,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

#[derive(Default)]
pub(super) struct Own<T> {
    owner: AtomicUsize,
    value: Mutex<T>,
}
pub(super) struct Held<'a, T>(MutexGuard<'a, T>, &'a AtomicUsize);
impl<T> Drop for Held<'_, T> {
    fn drop(&mut self) {
        self.1.store(0, Relaxed);
    }
}
impl<T> Deref for Held<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
impl<T> DerefMut for Held<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}
impl<T> Own<T> {
    /// 这个线程已经占着就是 `None`。上次占着的人 panic 过也接着用。
    /// `None` when this thread already holds it. Goes on after a holder panicked.
    pub(super) fn lock(&self) -> Option<Held<'_, T>> {
        thread_local!(static ME: u8 = const { 0 });
        let me = ME.with(|me| std::ptr::from_ref(me) as usize);
        let value = match self.value.try_lock() {
            Ok(value) => value,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) if self.owner.load(Relaxed) == me => return None,
            Err(TryLockError::WouldBlock) => self.value.lock().unwrap_or_else(|e| e.into_inner()),
        };
        self.owner.store(me, Relaxed);
        Some(Held(value, &self.owner))
    }
}
