//! 插件自己的数据，存成 JSON 文件：读不加锁，改完自动写盘。
//! The plugin's own data in a JSON file: read without locks and written out after changes.
use super::{
    core::Core,
    disk,
    error::{Error, Result, ResultExt},
    jobs::{Once, spawn},
    rcu::{Lease, Rcu},
    server::Server,
};
use crate::{Status, abi};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::ErrorKind,
    ops::Deref,
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
};

/// 改动攒多久写一次盘，和写不进去时多久再试，单位是刻。
/// How many ticks changes gather before a write, and before another try when it fails.
const GATHER: u32 = 20;
const RETRY: u32 = 200;

/// 插件自己的一份数据：领地、商店、传送点。所有岛都能读，读一次只取一个指针；改是抄一份改好再换上，
/// 所以适合读得多、改得少的。每名玩家一份的用 [`Stored`](super::Stored)。
///
/// 改完一秒内写进文件，先写临时文件再换名，关服前全部写完。文件是能看能改的 JSON。
///
/// Data of the plugin's own, such as claims, shops and warps. Every island can read it for the cost
/// of one pointer; a change copies it, edits the copy and swaps it in, so it suits data read far
/// more than changed. For one record per player use [`Stored`](super::Stored).
///
/// Changes reach the file within a second, through a temporary file and a rename, and all of them
/// before the server stops. The file is JSON that people can read and edit.
pub struct Saved<T>(Arc<Inner<T>>);
impl<T> Clone for Saved<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
struct Inner<T> {
    core: &'static Core,
    path: PathBuf,
    now: Rcu<T>,
    /// 改的人一个一个来。 / Changes take turns.
    editing: Mutex<()>,
    /// 写盘也是，旧的不会盖掉新的。 / So do writes, and an old one never lands on a newer.
    writing: Mutex<()>,
    dirty: AtomicBool,
    /// 已经排好一次写盘。 / A write is on its way.
    planned: AtomicBool,
}
/// 借到的一份，拿着它的时候别人改了也不变。 / A version that stays the same while you hold it.
pub struct Snapshot<'a, T>(Lease<'a, T>);
impl<T> Deref for Snapshot<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}
pub(super) trait Flush: Send + Sync {
    /// 有没写的就写掉。 / Writes what is not written yet.
    fn flush(&self) -> Result;
    /// 有没写的就排一次。 / Plans a write if there is something to write.
    fn kick(self: Arc<Self>);
}
fn lock(mutex: &Mutex<()>) -> MutexGuard<'_, ()> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl<T> Saved<T>
where
    T: Serialize + DeserializeOwned + Default + Clone + Send + Sync + 'static,
{
    /// `salvage` 时读不懂的文件挪开，从头开始；不然返回错误，文件不动。
    /// With `salvage` an unreadable file is moved aside for a fresh start; otherwise it is an error
    /// and the file stays as it is.
    pub(super) fn open(core: &'static Core, path: PathBuf, salvage: bool) -> Result<Self> {
        let name = || path.display().to_string();
        let now = match fs::read(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => T::default(),
            Err(error) => return Err(error).context(name()),
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(value) => value,
                Err(error) if !salvage => return Err(error).context(name()),
                Err(error) => {
                    let kept = disk::set_aside(&path).context(name())?;
                    let line = format!(
                        "{} 读不懂，从空的开始，原来的留在 / is unreadable, starting fresh and keeping it at {}: {error}",
                        name(),
                        kept.display(),
                    );
                    core.log.log(abi::LOG_ERROR, &line);
                    T::default()
                }
            },
        };
        let inner = Arc::new(Inner {
            core,
            path,
            now: Rcu::new(now),
            editing: Mutex::default(),
            writing: Mutex::default(),
            dirty: AtomicBool::new(false),
            planned: AtomicBool::new(false),
        });
        let mut saves = core.saves.lock().unwrap_or_else(PoisonError::into_inner);
        saves.push(inner.clone());
        Ok(Self(inner))
    }
    /// 现在的这一份。用完就放，别带过 `.await`，也别存起来。
    /// The current version. Let go of it soon; it does not cross an `.await` or get stored.
    pub fn read(&self) -> Snapshot<'_, T> {
        Snapshot(self.0.now.read())
    }
    /// 改一次。闭包返回 `Err` 就当没改过。闭包里别再改同一份数据，会一直等自己。
    /// Changes it. When the closure returns `Err` nothing changed. Do not change the same data
    /// again inside the closure, which would wait for itself.
    pub fn edit<R>(&self, f: impl FnOnce(&mut T) -> Result<R>) -> Result<R> {
        let inner = &self.0;
        let turn = lock(&inner.editing);
        let mut next = T::clone(&inner.now.read());
        let result = f(&mut next)?;
        inner.now.replace(next);
        inner.dirty.store(true, SeqCst);
        drop(turn);
        inner.clone().kick();
        Ok(result)
    }
    /// 现在就写盘，写好才返回。平时不用调，改过的一秒内自己会写。
    /// Writes it now and returns once done. Usually unneeded: changes are written within a second.
    pub fn save_now(&self) -> Result {
        self.0.flush()
    }
}
impl<T: Serialize + Send + Sync + 'static> Inner<T> {
    /// 过一会儿在后台线程上写。排不进去也不要紧，下次改动或关服时会写。
    /// Writes on a background thread a little later. If that cannot be planned, the next change or
    /// the shutdown writes it.
    fn plan(self: Arc<Self>, ticks: u32) {
        if self.planned.swap(true, SeqCst) {
            return;
        }
        let inner = self.clone();
        let body: Once = Box::new(move |core, _| {
            let again = inner.clone();
            let write: Once = Box::new(move |_, _| {
                inner.planned.store(false, SeqCst);
                let done = inner.flush();
                if done.is_err() {
                    inner.plan(RETRY);
                }
                done
            });
            let Err(status) = spawn(core, "Saved", None, write) else {
                return Ok(());
            };
            again.planned.store(false, SeqCst);
            // 后台只是一时排满就过会儿再试；别的原因再试也一样，当场写掉。
            // A full queue passes, so try later; nothing else would, so write right here.
            match status {
                Status::REFUSED => {
                    again.plan(RETRY);
                    Err(status.into())
                }
                _ => again.flush(),
            }
        });
        let task = Server::new(self.core).global().after(ticks);
        if task.submit("Saved", body).is_err() {
            self.planned.store(false, SeqCst);
        }
    }
}
impl<T: Serialize + Send + Sync + 'static> Flush for Inner<T> {
    fn flush(&self) -> Result {
        let _turn = lock(&self.writing);
        // 先清记号再读：之后的改动会再排一次。 / Cleared before reading, so later changes plan anew.
        if !self.dirty.swap(false, SeqCst) {
            return Ok(());
        }
        let written = serde_json::to_vec_pretty(&*self.now.read())
            .map_err(Error::from)
            .and_then(|bytes| Ok(disk::write(&self.path, &bytes)?));
        if written.is_err() {
            self.dirty.store(true, SeqCst);
        }
        written.context(self.path.display().to_string())
    }
    fn kick(self: Arc<Self>) {
        if self.dirty.load(SeqCst) {
            self.plan(GATHER);
        }
    }
}
