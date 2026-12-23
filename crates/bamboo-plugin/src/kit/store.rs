//! 按玩家、按岛存的东西：下线就清的临时表、冷却、跟着存档走的数据、岛自己的数据。
//! Data by player and by island: tables cleared on quit, cooldowns, data saved with the player and
//! an island's own.
use super::{
    core::Core,
    error::{Error, Result, ResultExt},
    id::PlayerId,
    island::Island,
    player::{Player, Whole},
    span::Span,
};
use crate::{PersistentKey, Status, abi};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::HashMap,
    hash::Hash,
    marker::PhantomData,
    sync::{
        Arc, Mutex, MutexGuard, TryLockError,
        atomic::{AtomicUsize, Ordering},
    },
};

/// 一片数据。宿主函数会在同一个线程上嵌套触发事件，普通的锁这时会把整个岛卡死；
/// 这里认得出是自己占着锁，直接 panic 说清楚。
///
/// One shard. Host functions may run events nested on the same thread, where a plain lock would
/// hang the whole island; this one notices that it is held right here and panics with the reason.
#[repr(align(128))]
struct Shard<K, T> {
    owner: AtomicUsize,
    all: Mutex<HashMap<K, T>>,
}
impl<K, T> Default for Shard<K, T> {
    fn default() -> Self {
        Self {
            owner: AtomicUsize::new(0),
            all: Mutex::default(),
        }
    }
}
struct Held<'a, K, T>(MutexGuard<'a, HashMap<K, T>>, &'a AtomicUsize);
impl<K, T> Drop for Held<'_, K, T> {
    fn drop(&mut self) {
        self.1.store(0, Ordering::Relaxed);
    }
}
impl<K: Eq + Hash, T> Shard<K, T> {
    fn lock(&self) -> Held<'_, K, T> {
        thread_local!(static ME: u8 = const { 0 });
        let me = ME.with(|me| std::ptr::from_ref(me) as usize);
        // 闭包 panic 过也接着用：每条数据只归一名玩家，坏不到别人。
        // Go on after a panic in a closure: each entry belongs to one player and harms no other.
        let all = match self.all.try_lock() {
            Ok(all) => all,
            Err(TryLockError::Poisoned(e)) => e.into_inner(),
            Err(TryLockError::WouldBlock) => {
                assert!(
                    self.owner.load(Ordering::Relaxed) != me,
                    "玩家表在自己的闭包里又被访问了：闭包里别调用会触发事件的函数 / a player table was used again inside its own closure: call nothing there that runs events"
                );
                self.all.lock().unwrap_or_else(|e| e.into_inner())
            }
        };
        self.owner.store(me, Ordering::Relaxed);
        Held(all, &self.owner)
    }
}

/// 每名在线玩家一份的数据。按连接存，下线自动清，重进是新的一份。
///
/// 分 16 片加锁：一名玩家同一时刻只在一座岛上，闭包里拿到的 `&mut` 不会和别的岛抢。
/// 闭包里只改数据，调宿主函数放到外面。
///
/// One value per online player, kept by connection: cleared on quit and new after a rejoin.
///
/// Sixteen locks share the work, and a player is on one island at a time, so islands do not fight
/// over the `&mut` in the closure. Only change the data there; call the host outside.
pub struct PlayerMap<T>(Arc<[Shard<abi::Handle, T>; 16]>);
impl<T> Clone for PlayerMap<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T> Default for PlayerMap<T> {
    fn default() -> Self {
        Self(Arc::new(std::array::from_fn(|_| Shard::default())))
    }
}
impl<T> PlayerMap<T> {
    fn shard(&self, player: abi::Handle) -> Held<'_, abi::Handle, T> {
        self.0[player as usize % 16].lock()
    }
    /// 读写这名玩家的那份，没有就先造一个缺省的。
    /// Reads and writes this player's value, starting from the default.
    pub fn with<R, A>(&self, player: Player<'_, A>, f: impl FnOnce(&mut T) -> R) -> R
    where
        T: Default,
    {
        let player = player.handle();
        f(self.shard(player).0.entry(player).or_default())
    }
    /// 抄一份出来，没有就是空。 / A copy of this player's value, if any.
    pub fn get<A>(&self, player: Player<'_, A>) -> Option<T>
    where
        T: Clone,
    {
        let player = player.handle();
        self.shard(player).0.get(&player).cloned()
    }
    /// 放进去，返回原来那份。 / Puts a value in and returns the old one.
    pub fn insert<A>(&self, player: Player<'_, A>, value: T) -> Option<T> {
        let player = player.handle();
        self.shard(player).0.insert(player, value)
    }
    /// 拿走。 / Takes the value out.
    pub fn take<A>(&self, player: Player<'_, A>) -> Option<T> {
        self.forget(player.handle())
    }
    pub(super) fn forget(&self, player: abi::Handle) -> Option<T> {
        self.shard(player).0.remove(&player)
    }
}

/// 冷却。按身份记，退出重进不会清零；过期的顺手清掉。
/// A cooldown, kept by identity so that rejoining does not reset it. Old entries go on their own.
#[derive(Clone)]
pub struct Cooldown(Arc<Timers>);
struct Timers {
    ticks: u32,
    until: [Shard<PlayerId, i64>; 16],
}
impl Cooldown {
    pub(super) fn new(ticks: u32) -> Self {
        Self(Arc::new(Timers {
            ticks,
            until: std::array::from_fn(|_| Shard::default()),
        }))
    }
    /// 用一次。还在冷却就返回给玩家看的提示，直接 `?` 就行。
    /// Uses it once. While it lasts this is an error that tells the player, so `?` is enough.
    #[track_caller]
    pub fn take<A>(&self, player: Player<'_, A>) -> Result {
        match self.left(player) {
            0 => {
                self.start(player);
                Ok(())
            }
            left => {
                let core = player.server.core;
                let time = Span::ticks(left.into()).show(core, player.handle());
                let line = core.phrase(player.handle(), "bamboo.cooldown", &[("time", time)]);
                Err(Error::say(line))
            }
        }
    }
    /// 还剩多少刻，0 表示可以用。 / Ticks left, 0 when ready.
    pub fn left<A>(&self, player: Player<'_, A>) -> u32 {
        let (now, id) = (player.server.tick(), player.id());
        let until = self.shard(id).0.get(&id).copied().unwrap_or(now);
        u32::try_from(until - now).unwrap_or(0)
    }
    /// 不管剩多少，从现在重新算。 / Starts over from now, whatever was left.
    pub fn start<A>(&self, player: Player<'_, A>) {
        let (now, id) = (player.server.tick(), player.id());
        let mut held = self.shard(id);
        let all = &mut held.0;
        if all.len() == all.capacity() {
            all.retain(|_, until| *until > now);
        }
        all.insert(id, now + i64::from(self.0.ticks));
    }
    fn shard(&self, id: PlayerId) -> Held<'_, PlayerId, i64> {
        self.0.until[id.uuid().low as usize % 16].lock()
    }
}

/// 跟着玩家存档走的一项数据，用 JSON 存进玩家的持久键。
///
/// 没有内存缓存：读一次解一次，改一次写一次，哪一刻存盘都是最新的。
///
/// One record saved with each player, as JSON in a persistent key.
///
/// Nothing is cached: each read decodes and each change writes, so any save has the latest.
pub struct Stored<T> {
    key: String,
    ty: PhantomData<fn() -> T>,
}
impl<T> Clone for Stored<T> {
    fn clone(&self) -> Self {
        Self::new(self.key.clone())
    }
}
impl<T> Stored<T> {
    pub(super) fn new(key: String) -> Self {
        Self {
            key,
            ty: PhantomData,
        }
    }
    fn key(&self) -> PersistentKey<'_, Vec<u8>> {
        PersistentKey::new(&self.key)
    }
}
impl<T: Serialize + DeserializeOwned + Default> Stored<T> {
    /// 读；没存过就是缺省值，存坏了报错，不会悄悄当成空的。
    /// Reads it, the default when never saved. Damaged data is an error, never silently empty.
    pub fn get<R: Whole>(&self, player: Player<'_, R>) -> Result<T> {
        match player.read(&self.key())? {
            Some(bytes) => Ok(serde_json::from_slice(&bytes).context(self.key.clone())?),
            None => Ok(T::default()),
        }
    }
    /// 写。 / Writes it.
    pub fn set<R: Whole>(&self, player: Player<'_, R>, value: &T) -> Result {
        player.write(&self.key(), &serde_json::to_vec(value)?)
    }
    /// 读出来改，改完写回；闭包返回 `Err` 就不写。
    /// Reads, changes and writes back; when the closure returns `Err` nothing is written.
    pub fn edit<A, R: Whole>(
        &self,
        player: Player<'_, R>,
        f: impl FnOnce(&mut T) -> Result<A>,
    ) -> Result<A> {
        let mut value = self.get(player)?;
        let result = f(&mut value)?;
        self.set(player, &value)?;
        Ok(result)
    }
    /// 删掉。 / Deletes it.
    pub fn clear<R: Whole>(&self, player: Player<'_, R>) -> Result {
        let api = player.server.core.api;
        match self.key().remove(api, player.data()) {
            Err(Status::NOT_FOUND) => Ok(()),
            other => Ok(other?),
        }
    }
}

/// 每座岛一份的数据，各岛只看得到自己的，没有锁也不会抢：每刻的计数、这一带的波次。岛没了就没了，
/// 不存盘。
///
/// 两座岛并成一座时缺省留下接收那座岛的一份，另一份丢掉；要合起来用 [`App::island_state_merged`]
/// (super::App::island_state_merged)。
///
/// One value per island. An island only sees its own, without locks or contention: counters of the
/// tick, waves of an area. It ends with the island and is never saved.
///
/// When two islands join, the receiving one's value stays and the other is dropped, unless you
/// combine them through [`App::island_state_merged`](super::App::island_state_merged).
pub struct IslandState<T> {
    slot: u64,
    ty: PhantomData<fn() -> T>,
}
impl<T> Clone for IslandState<T> {
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for IslandState<T> {}
/// 从这里往上编，不和插件自己用的槽号撞。
/// Counted from here so as not to meet slots the plugin numbers itself.
const SLOTS: u64 = 1 << 63;
impl<T: Serialize + DeserializeOwned + Default> IslandState<T> {
    pub(super) fn new(at: usize) -> Self {
        Self {
            slot: SLOTS + at as u64,
            ty: PhantomData,
        }
    }
    /// 本岛的一份。 / This island's value.
    pub fn get(self, island: Island<'_>) -> Result<T> {
        match island.api().island_value(self.slot) {
            Err(Status::NOT_FOUND) => Ok(T::default()),
            json => Ok(serde_json::from_str(&json?)?),
        }
    }
    /// 换掉本岛的一份。 / Replaces this island's value.
    pub fn set(self, island: Island<'_>, value: &T) -> Result {
        let json = serde_json::to_string(value)?;
        Ok(island.api().set_island_value(self.slot, &json)?)
    }
    /// 读出来改，改完写回；闭包返回 `Err` 就不写。
    /// Reads, changes and writes back; when the closure returns `Err` nothing is written.
    pub fn edit<R>(self, island: Island<'_>, f: impl FnOnce(&mut T) -> Result<R>) -> Result<R> {
        let mut value = self.get(island)?;
        let result = f(&mut value)?;
        self.set(island, &value)?;
        Ok(result)
    }
    pub(super) fn slot(self) -> u64 {
        self.slot
    }
}
/// 两座岛的一份怎么并成一份。 / How two islands' values become one.
pub(super) struct Joined {
    pub core: &'static Core,
    pub join: Join,
}
type Join = Box<dyn Fn(&str, &str) -> Result<String> + Send + Sync>;
pub(super) unsafe extern "C" fn joined(
    _: u64,
    kept: abi::Str,
    dropped: abi::Str,
    out: *mut abi::TextBuffer,
    user: u64,
) -> Status {
    let joined = unsafe { &*(user as *const Joined) };
    let strikes = std::sync::atomic::AtomicU32::new(0);
    let mut short = false;
    let run = || {
        let (kept, dropped) = unsafe { (kept.as_str(), dropped.as_str()) };
        let (kept, dropped) = kept.zip(dropped).ok_or(Status::INVALID)?;
        let out = unsafe { out.as_mut() }.ok_or(Status::INVALID)?;
        let value = (joined.join)(kept, dropped)?;
        out.len = value.len();
        short = value.len() > out.capacity || out.ptr.is_null();
        if !short {
            unsafe { std::ptr::copy_nonoverlapping(value.as_ptr(), out.ptr, value.len()) };
        }
        Ok(())
    };
    match super::core::guard(joined.core, "island_state_merged", &strikes, run, || 0) {
        // 宿主照 `len` 换大的缓冲再来一次。 / The host comes again with a buffer of `len`.
        Status::OK if short => Status::TOO_SMALL,
        status => status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        panic::{AssertUnwindSafe, catch_unwind},
        thread,
        time::Duration,
    };

    #[test]
    fn reentry_says_so_instead_of_hanging_and_other_threads_just_wait() {
        let shard = Shard::<u64, u32>::default();
        let held = shard.lock();
        let again = catch_unwind(AssertUnwindSafe(|| drop(shard.lock())));
        let why = again.unwrap_err();
        let why = why.downcast_ref::<&str>().copied().unwrap_or_default();
        assert!(why.contains("在自己的闭包里又被访问了"), "{why}");
        thread::scope(|scope| {
            let other = scope.spawn(|| shard.lock().0.insert(1, 7));
            thread::sleep(Duration::from_millis(20));
            drop(held);
            assert_eq!(other.join().unwrap(), None);
        });
        assert_eq!(shard.lock().0.get(&1), Some(&7));
    }
}
