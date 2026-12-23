//! 导出宏的状态：装好的插件实例，以及回调怎么找到它。
//! State behind the export macro: the loaded plugin and how callbacks reach it.
use crate::{Entries, Logger, Plugin, Registrar, abi, abi::Status, context, dev_state, guarded};
use std::{
    cell::Cell,
    path::PathBuf,
    ptr,
    sync::atomic::{AtomicPtr, AtomicUsize, Ordering},
};

struct Live<P> {
    plugin: P,
    log: Logger,
    /// 宿主的小版本。 / The host's minor version.
    minor: u16,
    /// 插件目录，开发重启存取状态用。 / Plugin directory for dev state.
    dir: PathBuf,
}

/// 各岛的线程会同时进同一个插件。在途数分开放在各自的缓存行里，互不相让；停用时把指针
/// 换空，数到全为零才放掉实例。
/// Island threads enter one plugin at the same time. In-flight counts sit on separate cache
/// lines so entering never contends; disabling clears the pointer and frees the instance only
/// once every count reads zero.
pub(crate) const SHARDS: usize = 16;

#[derive(Debug)]
#[repr(align(128))]
struct Shard(AtomicUsize);

/// 每个入口独立。 / One per exported entry.
#[doc(hidden)]
pub struct Instance<P> {
    live: AtomicPtr<Live<P>>,
    entered: [Shard; SHARDS],
}

struct Entered<'a>(&'a AtomicUsize);
impl Drop for Entered<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub(crate) fn shard() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! { static MINE: Cell<usize> = const { Cell::new(usize::MAX) }; }
    MINE.with(|mine| {
        if mine.get() == usize::MAX {
            mine.set(NEXT.fetch_add(1, Ordering::Relaxed) % SHARDS);
        }
        mine.get()
    })
}

impl<P: Plugin> Instance<P> {
    #[doc(hidden)]
    pub const fn empty() -> Self {
        Self {
            live: AtomicPtr::new(ptr::null_mut()),
            entered: [const { Shard(AtomicUsize::new(0)) }; SHARDS],
        }
    }

    /// 借用实例跑一段；登记在先、读指针在后，和 [`Self::retire`] 的顺序相反。
    /// Borrow the instance for `f`. Entering precedes reading the pointer, the reverse of
    /// [`Self::retire`], so one side always sees the other.
    fn with<R>(&self, f: impl FnOnce(&Live<P>) -> R) -> Option<R> {
        let count = &self.entered[shard()].0;
        count.fetch_add(1, Ordering::SeqCst);
        let _entered = Entered(count);
        let live = self.live.load(Ordering::SeqCst);
        // 登记期间 retire 不会放掉它。 / `retire` keeps it alive while this thread is entered.
        unsafe { live.as_ref() }.map(f)
    }

    /// 取下实例。还有回调在里面时等一小会儿，等不到就留着不放。
    /// Take the instance down. Waits briefly for callbacks inside, or else leaks it.
    fn retire(&self) -> Option<Box<Live<P>>> {
        let old = self.live.swap(ptr::null_mut(), Ordering::SeqCst);
        if old.is_null() {
            return None;
        }
        for _ in 0..100 {
            if self.entered.iter().all(|s| s.0.load(Ordering::SeqCst) == 0) {
                return Some(unsafe { Box::from_raw(old) });
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        None
    }

    /// # Safety
    /// 两个参数都必须指向带有效尺寸前缀的契约记录，视图在本次调用内有效。
    /// Both pointers must identify ABI records with valid size prefixes and call-scoped views.
    pub unsafe fn load(
        &self,
        host: *const abi::HostTable,
        info: *const abi::LoadInfo,
        entries: Entries,
    ) -> Status {
        let reg = match unsafe { Registrar::read(host, info, entries) } {
            Ok(reg) => reg,
            Err(status) => return status,
        };
        crate::watch_panics();
        guarded(Some(reg.log), || {
            // 库不会卸载，同一个进程里停服再开会再装一次。上一局没走到停用的实例换下来，
            // 说不准还有没有回调停在里面，所以不析构。
            // Libraries are never unloaded, so stopping and starting the server in one process
            // loads again. An instance the last run never disabled is replaced; a callback may
            // still be stuck inside it, so it is not dropped.
            let old = self.live.swap(ptr::null_mut(), Ordering::SeqCst);
            if !old.is_null() {
                reg.log.log(
                    abi::LOG_WARN,
                    "上一局没有正常停用，换上新的实例 / the previous run never disabled this plugin; starting a fresh instance",
                );
            }
            match P::on_load(&reg) {
                Ok(mut plugin) => {
                    if let Some(state) = dev_state::read(&reg.dir, reg.log) {
                        plugin.restore_dev_state(&state);
                    }
                    let live = Box::new(Live {
                        plugin,
                        log: reg.log,
                        minor: reg.api.0.abi_minor,
                        dir: reg.dir.clone(),
                    });
                    self.live.store(Box::into_raw(live), Ordering::SeqCst);
                    Status::OK
                }
                Err(status) if status != Status::OK => status,
                Err(_) => Status::INVALID,
            }
        })
    }

    #[doc(hidden)]
    pub fn callback(&self, f: impl FnOnce(&P) -> Result<(), Status>) -> Status {
        self.callback_live(|live| f(&live.plugin))
    }
    fn callback_live(&self, f: impl FnOnce(&Live<P>) -> Result<(), Status>) -> Status {
        self.with(|live| guarded(Some(live.log), || f(live).err().unwrap_or(Status::OK)))
            .unwrap_or(Status::NO_CONTEXT)
    }

    /// # Safety
    /// 指针指向完整的对应事件，借用截至回调结束。 / The complete matching event is borrowed for this call.
    #[doc(hidden)]
    pub unsafe fn event(&self, p: *mut abi::EventHeader, user: u64, monitor: bool) -> Status {
        self.callback(|plugin| {
            let mut e = unsafe { context::event(p) }?;
            if monitor {
                plugin.on_monitor(&e, user)
            } else {
                let result = plugin.on_event(&mut e, user);
                // 取消当场就算数，后面的 `?` 出错不撤回它：拦下了破坏、提示却没发出去，仍然是拦下了。
                // A veto stands even when a later `?` fails: the break stays blocked although
                // the message about it could not be sent.
                unsafe { (*p).flags = u16::from(e.cancelled()) };
                result
            }
        })
    }

    /// # Safety
    /// 记录、视图和出参在本次调用内有效。 / The record, views and output are valid for this call.
    #[doc(hidden)]
    pub unsafe fn permission(
        &self,
        subject: *const abi::PermissionSubject,
        key: abi::Str,
        user: u64,
        out: *mut u8,
    ) -> Status {
        self.callback_live(|live| {
            if subject.is_null() {
                return Err(Status::INVALID);
            }
            // 这份记录不带大小，`dimension` 是 1.4 加的，更旧的宿主那里没有。
            // The record carries no size; hosts before 1.4 have no `dimension` at its end.
            let known = if live.minor < 4 {
                std::mem::offset_of!(abi::PermissionSubject, dimension)
            } else {
                size_of::<abi::PermissionSubject>()
            };
            let subject = unsafe { context::prefix(subject, known) };
            let (key, name) = unsafe { (key.as_str(), subject.name.as_str()) };
            if out.is_null() {
                return Err(Status::INVALID);
            }
            let player = crate::PermissionPlayer {
                player: subject.player,
                uuid: subject.uuid,
                name: name.ok_or(Status::INVALID)?,
                level: subject.level,
                dimension: subject.dimension,
            };
            let key = key.ok_or(Status::INVALID)?;
            let answer = live.plugin.on_permission_query(player, key, user)?;
            unsafe { out.write(answer.map_or(abi::PERMISSION_DEFAULT, u8::from)) };
            Ok(())
        })
    }

    /// # Safety
    /// 副本里的指针在本次调用内有效。 / The copy's pointers are valid for this call.
    #[doc(hidden)]
    pub unsafe fn chunk(&self, view: *const abi::ChunkView, user: u64) -> Status {
        self.callback(|plugin| {
            let chunk = unsafe { crate::ChunkCopy::from_abi(view) }?;
            plugin.on_chunk(chunk, user)
        })
    }

    /// # Safety
    /// 视图和出参在本次调用内有效。 / The views and output are valid for this call.
    #[doc(hidden)]
    pub unsafe fn merge(
        &self,
        slot: u64,
        kept: abi::Str,
        dropped: abi::Str,
        out: *mut abi::TextBuffer,
        user: u64,
    ) -> Status {
        self.callback(|plugin| {
            let (kept, dropped) = unsafe { (kept.as_str(), dropped.as_str()) };
            let out = unsafe { out.as_mut() }.ok_or(Status::INVALID)?;
            let (kept, dropped) = kept.zip(dropped).ok_or(Status::INVALID)?;
            let value = plugin.on_islands_merged(slot, kept, dropped, user)?;
            out.len = value.len();
            if value.len() > out.capacity {
                return Err(Status::TOO_SMALL);
            }
            if !value.is_empty() {
                if out.ptr.is_null() {
                    return Err(Status::INVALID);
                }
                unsafe { ptr::copy_nonoverlapping(value.as_ptr(), out.ptr, value.len()) };
            }
            Ok(())
        })
    }

    /// # Safety
    /// 视图和回信出口在本次调用内有效。 / The views and answer sink are valid for this call.
    #[doc(hidden)]
    pub unsafe fn service(
        &self,
        caller: abi::Str,
        request: abi::Str,
        answer: abi::ServiceAnswerFn,
        output: *mut u8,
        user: u64,
    ) -> Status {
        self.callback(|plugin| {
            let (caller, request) = unsafe { (caller.as_str(), request.as_str()) };
            let (caller, request) = caller.zip(request).ok_or(Status::INVALID)?;
            let text = plugin.on_service_call(caller, request, user)?;
            context::result(unsafe { answer(output, abi::Str::borrowed(&text)) })
        })
    }

    #[doc(hidden)]
    pub fn enable(&self) -> Status {
        let status = self
            .with(|live| guarded(Some(live.log), || live.plugin.on_enable()))
            .unwrap_or(Status::NO_CONTEXT);
        if status != Status::OK
            && let Some(live) = self.retire()
        {
            let log = live.log;
            guarded(Some(log), || {
                drop(live);
                Status::OK
            });
        }
        status
    }

    #[doc(hidden)]
    pub fn disable(&self) -> Status {
        let done = self.with(|live| {
            let status = guarded(Some(live.log), || live.plugin.on_disable());
            let saved = guarded(Some(live.log), || {
                dev_state::save(&live.dir, &live.plugin, live.log);
                Status::OK
            });
            [status, saved]
        });
        let Some([status, saved]) = done else {
            return Status::NO_CONTEXT;
        };
        let dropped = self.retire().map_or(Status::OK, |live| {
            let log = live.log;
            guarded(Some(log), || {
                drop(live);
                Status::OK
            })
        });
        [status, saved, dropped]
            .into_iter()
            .find(|status| *status != Status::OK)
            .unwrap_or(Status::OK)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    /// 记下自己析构过几次。 / Records how often it was dropped.
    struct Whole(Vec<u64>, &'static AtomicUsize);
    impl Plugin for Whole {
        fn on_load(_: &Registrar) -> Result<Self, Status> {
            unreachable!("installed by hand")
        }
    }
    impl Drop for Whole {
        fn drop(&mut self) {
            self.0.fill(0);
            self.1.fetch_add(1, Ordering::SeqCst);
        }
    }
    fn install(instance: &Instance<Whole>) -> &'static AtomicUsize {
        extern "C" fn log(_: u8, _: abi::Str) -> Status {
            Status::OK
        }
        let dropped = &*Box::leak(Box::new(AtomicUsize::new(0)));
        let live = Box::new(Live {
            plugin: Whole(vec![7; 64], dropped),
            log: Logger(log),
            minor: 0,
            dir: PathBuf::new(),
        });
        instance.live.store(Box::into_raw(live), Ordering::SeqCst);
        dropped
    }
    fn whole(plugin: &Whole) -> bool {
        plugin.0.iter().all(|&n| n == 7)
    }

    /// 装载、停用的同时别的线程不停地进来：进得来的都看见完整的实例。停用时等得齐就当场析构，
    /// 恰好一次；机器太忙，等满了还有人停在里面，就留着，以后也不析构。
    ///
    /// Threads keep entering while the instance is loaded and disabled over and over: whoever gets
    /// in sees a whole instance. Disabling drops it right there and exactly once, unless the machine
    /// is so busy that someone is still inside after the full wait; then it stays for good.
    #[test]
    fn callbacks_never_see_a_dropped_instance() {
        static MET: AtomicUsize = AtomicUsize::new(0);
        static INSTANCE: Instance<Whole> = Instance::empty();
        let done = AtomicBool::new(false);
        let drops: Vec<_> = std::thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| {
                    while !done.load(Ordering::Relaxed) {
                        let met = INSTANCE.callback(|plugin| {
                            assert!(whole(plugin));
                            Ok(())
                        });
                        assert!(met == Status::OK || met == Status::NO_CONTEXT, "{met}");
                        MET.fetch_add(usize::from(met == Status::OK), Ordering::Relaxed);
                    }
                });
            }
            // 出错时也要叫停别的线程，不然测试一直不结束。
            // Stop the other threads on a failure too, or the test would never end.
            struct Stop<'a>(&'a AtomicBool);
            impl Drop for Stop<'_> {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }
            let _stop = Stop(&done);
            (0..300)
                .map(|round| {
                    let dropped = install(&INSTANCE);
                    std::thread::yield_now();
                    // 机器太忙时三百轮跑完别的线程可能还没开工，先等到有人进来过。
                    // On a busy machine all rounds could end before any thread starts, so wait for
                    // the first one to get in.
                    while MET.load(Ordering::Relaxed) == 0 {
                        std::thread::yield_now();
                    }
                    let start = std::time::Instant::now();
                    assert_eq!(INSTANCE.disable(), Status::OK);
                    let waited = start.elapsed();
                    let times = dropped.load(Ordering::SeqCst);
                    // 没析构的，一定是等满了。 / Whatever was not dropped must have had the full wait.
                    let patient = waited >= std::time::Duration::from_millis(100);
                    assert!(
                        times == 1 || times == 0 && patient,
                        "{round}: {times}, {waited:?}"
                    );
                    (dropped, times)
                })
                .collect()
        });
        for (dropped, times) in drops {
            assert_eq!(dropped.load(Ordering::SeqCst), times);
        }
        // 人都走了，在途数归零，这时一定析构。 / With everyone gone the counts are zero and it must be dropped.
        let dropped = install(&INSTANCE);
        assert_eq!(INSTANCE.disable(), Status::OK);
        assert_eq!(dropped.load(Ordering::SeqCst), 1);
    }

    /// 停用时有人一直停在里面：留着给它用，它走了也不析构。
    /// Someone stays inside while it is disabled: it is left to them and not dropped afterwards.
    #[test]
    fn an_instance_still_in_use_is_kept() {
        static INSTANCE: Instance<Whole> = Instance::empty();
        let dropped = install(&INSTANCE);
        let (inside, entered) = std::sync::mpsc::channel();
        let (leave, left) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let user = scope.spawn(move || {
                INSTANCE.callback(|plugin| {
                    inside.send(()).unwrap();
                    let _ = left.recv();
                    assert!(whole(plugin));
                    Ok(())
                })
            });
            entered.recv().unwrap();
            assert_eq!(INSTANCE.disable(), Status::OK);
            assert_eq!(dropped.load(Ordering::SeqCst), 0);
            assert_eq!(INSTANCE.callback(|_| Ok(())), Status::NO_CONTEXT);
            drop(leave);
            assert_eq!(user.join().unwrap(), Status::OK);
        });
        assert_eq!(dropped.load(Ordering::SeqCst), 0);
    }
}
