//! 插件自己的数据，存成 JSON 文件：读不加锁，改完自动写盘。
//! The plugin's own data in a JSON file: read without locks and written out after changes.
use super::{
    core::Core,
    disk,
    error::{Error, Result, ResultExt, blame},
    jobs::{Once, spawn},
    own::Own,
    rcu::{Lease, Rcu},
    server::Server,
};
use crate::{Status, abi};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    fs,
    io::ErrorKind,
    marker::PhantomData,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::SeqCst},
    },
    thread,
    time::{Duration, Instant},
};

/// 改动攒多久写一次盘，和写不进去时多久再试，单位是刻。
/// How many ticks changes gather before a write, and before another try when it fails.
const GATHER: u32 = 20;
const RETRY: u32 = 200;
/// 说好的写盘过了点这么久还没来，就当它不会来了：关服时排着的后台任务会整批作废。
/// When a planned write is this late, take it as lost: a stopping server drops queued tasks.
const LATE: u64 = 4000;
/// 上次写出来不到这么大时，每次改动当场核对存不存得下、读不读得回，几微秒的事。
/// Below this size as last written, every change is checked on the spot for whether it can be
/// stored and read back, which takes microseconds.
const SMALL: usize = 4096;

/// 插件自己的一份数据：领地、商店、传送点。所有岛都能读，读一次只取一个指针；改是抄一份改好再换上，
/// 所以适合读得多、改得少的。每名玩家一份的用 [`Stored`](super::Stored)。
///
/// 改完一秒内写进文件，先写临时文件再换名，关服前全部写完。文件是能看能改的 JSON。写之前先核对读不读得回来，
/// 读不回的（小数是 NaN、表的键不是文字）是错误，不会盖掉好的那份。
///
/// 升级时给 `T` 加字段，要在结构体上写 `#[serde(default)]`，不然旧文件里没有它，插件装不上。
///
/// Data of the plugin's own, such as claims, shops and warps. Every island can read it for the cost
/// of one pointer; a change copies it, edits the copy and swaps it in, so it suits data read far
/// more than changed. For one record per player use [`Stored`](super::Stored).
///
/// Changes reach the file within a second, through a temporary file and a rename, and all of them
/// before the server stops. The file is JSON that people can read and edit. What would not read
/// back, such as NaN or a map whose keys are not text, is an error and never replaces a good file.
///
/// To add a field to `T` in an update, put `#[serde(default)]` on the struct; without it the old
/// file lacks the field and the plugin does not load.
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
    editing: Own<()>,
    /// 写盘也是，旧的不会盖掉新的。 / So do writes, and an old one never lands on a newer.
    writing: Mutex<()>,
    dirty: AtomicBool,
    /// 排好的一次写盘最晚什么时候来，见 [`now`]；0 是没有。
    /// The latest a planned write can come, see [`now`]; 0 for none.
    planned: AtomicU64,
    /// 上次写出来几个字节，存不下时是 0。 / Bytes last written, 0 after it could not be stored.
    size: AtomicUsize,
}
/// 借到的一份，拿着它的时候别人改了也不变。 / A version that stays the same while you hold it.
pub struct Snapshot<'a, T>(Lease<'a, T>, PhantomData<*const ()>);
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
    fn path(&self) -> &Path;
}
/// 从头一次问算起的毫秒数，不会是 0。 / Milliseconds since first asked, never 0.
fn now() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}
/// 写成 JSON，确认读得回来。 / Writes it as JSON and makes sure it reads back.
fn encode<T: Serialize + DeserializeOwned>(value: &T) -> Result<Vec<u8>> {
    let note = "存成 JSON 以后读不回来，小数不能是 NaN，表的键只能是文字、整数或 PlayerId，别的键改成 Vec<(键, 值)> / this does not survive as JSON: no NaN, and map keys are text, integers or PlayerId; use Vec<(key, value)> for other keys";
    let bytes = serde_json::to_vec_pretty(value).context(note)?;
    serde_json::from_slice::<T>(&bytes).context(note)?;
    Ok(bytes)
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
        let mut saves = core.saves.lock().unwrap_or_else(PoisonError::into_inner);
        if saves.iter().any(|save| save.path() == path) {
            return Err(Error::new(format!(
                "{} 打开了两次，两份会互相盖掉：开一次，再 `clone()` / was opened twice and the two would overwrite each other: open it once and `clone()` it",
                name()
            )));
        }
        let mut size = 0;
        let now = match fs::read(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => T::default(),
            Err(error) => return Err(error).context(name()),
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(value) => {
                    size = bytes.len();
                    value
                }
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
            editing: Own::default(),
            writing: Mutex::default(),
            dirty: AtomicBool::new(false),
            planned: AtomicU64::new(0),
            size: AtomicUsize::new(size),
        });
        saves.push(inner.clone());
        Ok(Self(inner))
    }
    /// 现在的这一份。用完就放，别带过 `.await`，也别存起来。
    /// The current version. Let go of it soon; it does not cross an `.await` or get stored.
    pub fn read(&self) -> Snapshot<'_, T> {
        Snapshot(self.0.now.read(), PhantomData)
    }
    /// 改一次。闭包返回 `Err` 就当没改过。闭包里再改同一份是错误，包括调用的宿主函数触发了自己的
    /// 监听器：闭包里只改数据。
    ///
    /// Changes it. When the closure returns `Err` nothing changed. Changing the same data again
    /// inside the closure is an error, also when a host function called there runs a listener of
    /// yours: only change the data there.
    #[track_caller]
    pub fn edit<R>(&self, f: impl FnOnce(&mut T) -> Result<R>) -> Result<R> {
        blame!({
            let inner = &self.0;
            let Some(turn) = inner.editing.lock() else {
                return Err(Error::new(
                    "正在改这份数据，闭包里不能再改一次 / this data is being changed right here, the closure cannot change it again",
                ));
            };
            let mut next = T::clone(&inner.now.read());
            let result = f(&mut next)?;
            if inner.size.load(SeqCst) < SMALL {
                encode(&next)?;
            }
            inner.now.replace(next);
            inner.dirty.store(true, SeqCst);
            drop(turn);
            inner.clone().kick();
            Ok(result)
        })
    }
    /// 现在就写盘，写好才返回。平时不用调，改过的一秒内自己会写。
    /// Writes it now and returns once done. Usually unneeded: changes are written within a second.
    #[track_caller]
    pub fn save_now(&self) -> Result {
        blame!(self.0.flush())
    }
}
impl<T: Serialize + DeserializeOwned + Send + Sync + 'static> Inner<T> {
    /// 过一会儿在后台线程上写。宿主不收任务时（关服、`load` 里、插件自己的线程上）自己起一个线程写；
    /// 只是排满的话等下次改动或关服。
    ///
    /// Writes on a background thread a little later. Where the host takes no tasks (stopping, in
    /// `load`, on the plugin's own threads) a thread of its own writes; when the queue is merely
    /// full, the next change or the shutdown does.
    fn plan(self: Arc<Self>, ticks: u32) {
        let (now, last) = (now(), self.planned.load(SeqCst));
        let due = now + u64::from(ticks) * 50 + LATE;
        if last > now
            || self
                .planned
                .compare_exchange(last, due, SeqCst, SeqCst)
                .is_err()
        {
            return;
        }
        let inner = self.clone();
        let body: Once = Box::new(move |core, _| {
            let again = inner.clone();
            let write: Once = Box::new(move |_, _| {
                inner.planned.store(0, SeqCst);
                let done = inner.flush();
                if done.is_err() {
                    inner.plan(RETRY);
                }
                done
            });
            let Err(status) = spawn(core, "Saved", None, write) else {
                return Ok(());
            };
            again.planned.store(0, SeqCst);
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
        match task.submit("Saved", body).map_err(|error| error.status()) {
            Ok(_) => {}
            Err(Some(Status::REFUSED)) => self.planned.store(0, SeqCst),
            Err(_) => self.write_alone(),
        }
    }
    fn write_alone(self: Arc<Self>) {
        let run = move || {
            thread::sleep(Duration::from_millis(200));
            self.planned.store(0, SeqCst);
            if let Err(error) = self.flush() {
                self.core
                    .log
                    .log(abi::LOG_ERROR, &format!("Saved: {error:?}"));
            }
        };
        let _ = thread::Builder::new()
            .name("bamboo-saved".into())
            .spawn(run);
    }
}
/// 没写成就把「有改动」还回去，序列化 panic 也一样。
/// Puts "changed" back unless the write went through, a panic while serializing included.
struct Unwritten<'a>(&'a AtomicBool, bool);
impl Drop for Unwritten<'_> {
    fn drop(&mut self) {
        if self.1 {
            self.0.store(true, SeqCst);
        }
    }
}
impl<T: Serialize + DeserializeOwned + Send + Sync + 'static> Flush for Inner<T> {
    fn path(&self) -> &Path {
        &self.path
    }
    fn flush(&self) -> Result {
        let _turn = self.writing.lock().unwrap_or_else(PoisonError::into_inner);
        // 先清记号再读：之后的改动会再排一次。 / Cleared before reading, so later changes plan anew.
        if !self.dirty.swap(false, SeqCst) {
            return Ok(());
        }
        let mut unwritten = Unwritten(&self.dirty, true);
        let name = || self.path.display().to_string();
        self.size.store(0, SeqCst);
        let bytes = encode(&*self.now.read()).context(name())?;
        self.size.store(bytes.len(), SeqCst);
        disk::write(&self.path, &bytes).context(name())?;
        unwritten.1 = false;
        Ok(())
    }
    fn kick(self: Arc<Self>) {
        if self.dirty.load(SeqCst) {
            self.plan(GATHER);
        }
    }
}
