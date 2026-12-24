//! 原生代码踩了坏地址时，进程由系统收掉，Rust 的 panic 钩子轮不到。这里登记致命信号（Windows 是
//! 未处理异常）的处理函数，只做一件事：写下当时在跑哪个插件的哪个回调，然后照常让系统终止进程，
//! 退出码、核心转储、系统的崩溃报告都不变。
//!
//! 处理函数里不分配、不加锁：文字和路径开服时就拼好，插件的名字直接从栈上的回调记录里读。平时
//! 没有开销，宿主本来就记着这份记录。
//!
//! When native code touches a bad address the system ends the process and Rust's panic hook never
//! runs. This registers a handler for fatal signals (unhandled exceptions on Windows) that only
//! writes down which callback of which plugin was running, then lets the system end the process as
//! usual: exit status, core dump and the system's own report stay the same.
//!
//! The handler neither allocates nor locks. Texts and path are prepared at startup and the plugin's
//! name is read from the callback record on the stack, which the host keeps anyway, so nothing is
//! paid while all is well.
use std::{
    cell::UnsafeCell,
    fs,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering},
    },
};

#[cfg_attr(windows, path = "native/windows.rs")]
#[cfg_attr(not(windows), path = "native/unix.rs")]
mod system;

/// 刚写下、还没被下次开服收走的报告。 / A report the next start has not picked up yet.
const FRESH: &str = ".new";

/// 开服时拼好的东西。 / What is prepared at startup.
struct Prepared {
    path: system::NotePath,
    /// 版本、开服时间、进程号。 / Build, start time and process id.
    tail: String,
}
static PREPARED: OnceLock<Prepared> = OnceLock::new();
/// 装着的插件，写成一行。换下来的不释放，处理函数可能正在读。
/// Loaded plugins on one line. Replaced ones are leaked, since the handler may be reading them.
static LOADED: AtomicPtr<String> = AtomicPtr::new(std::ptr::null_mut());
/// 正在写说明的线程，和写完了没有。 / The thread writing the note, and whether it is done.
static WRITER: AtomicUsize = AtomicUsize::new(0);
static WRITTEN: AtomicBool = AtomicBool::new(false);

/// 上一次运行是这样没的。 / How the previous run ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LastCrash {
    /// `crash-reports/` 里的文件名。 / The file name in `crash-reports/`.
    pub report: String,
    /// 插件和回调；不在回调里就没有。 / Plugin and callback, if inside one.
    pub inside: Option<(String, String)>,
    /// 报告没写完（例如盘满了），不知道当时在跑什么。
    /// The report was cut short, say by a full disk, so what was running is unknown.
    pub cut: bool,
}
static LAST: Mutex<Option<LastCrash>> = Mutex::new(None);

pub(super) fn install(dir: &Path, build: &str) {
    adopt(dir);
    let (stamp, pid) = (super::timestamp(), std::process::id());
    let dir = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let Some(path) = system::note_path(&dir.join(format!("native-{stamp}-{pid}.txt{FRESH}")))
    else {
        return;
    };
    let tail = format!("\nBuild: {build}\nStarted: {stamp}\nProcess: {pid}\n");
    if PREPARED.set(Prepared { path, tail }).is_ok() {
        system::register();
    }
}

/// 收走上次留下的报告：改成和别的崩溃报告一样的名字，记下来等日志装好了再说。
/// Pick up a report left by the last run: give it the name crash reports have and keep it until
/// there is a log to mention it in.
fn adopt(dir: &Path) {
    let mut found: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().and_then(|name| name.to_str());
            name.is_some_and(|name| {
                name.starts_with("native-") && name.ends_with(&format!(".txt{FRESH}"))
            })
        })
        .filter_map(|path| Some((fs::metadata(&path).ok()?.modified().ok()?, path)))
        .collect();
    found.sort();
    for (at, path) in found {
        let text = fs::read(&path).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let stamp = chrono::DateTime::<chrono::Local>::from(at).format("%Y-%m-%d_%H.%M.%S");
        let Some(to) = unused(dir, &stamp.to_string()) else {
            continue;
        };
        if fs::rename(&path, &to).is_err() {
            continue;
        }
        let field = |name: &str| {
            let line = text.lines().find_map(|line| line.strip_prefix(name))?;
            Some(line.trim().to_owned())
        };
        let report = to.file_name().unwrap_or_default().to_string_lossy();
        *LAST.lock().unwrap_or_else(PoisonError::into_inner) = Some(LastCrash {
            report: report.into_owned(),
            inside: field("Plugin: ").zip(field("Callback: ")),
            cut: !text.contains("\nCallback: ") && !text.contains(OUTSIDE),
        });
    }
}

fn unused(dir: &Path, stamp: &str) -> Option<PathBuf> {
    (1..1000)
        .map(|index| match index {
            1 => dir.join(format!("crash-{stamp}-server.txt")),
            index => dir.join(format!("crash-{stamp}-{index}-server.txt")),
        })
        .find(|path| !path.exists())
}

/// 上一次运行因为致命错误没了的话，是怎么没的。 / How the previous run crashed, if it did.
pub(crate) fn last_crash() -> Option<LastCrash> {
    LAST.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

/// 在日志里说一次上次是怎么没的。 / Mention once in the log how the last run ended.
pub(crate) fn log_last_crash() {
    static ONCE: AtomicBool = AtomicBool::new(false);
    let Some(last) = last_crash() else { return };
    if ONCE.swap(true, Ordering::Relaxed) {
        return;
    }
    let (zh, en) = last.words();
    tracing::error!("{zh}");
    tracing::error!("{en}");
}

impl LastCrash {
    pub(crate) fn words(&self) -> (String, String) {
        let report = &self.report;
        match &self.inside {
            Some((plugin, callback)) => (
                format!(
                    "上次服务器是在插件 {plugin} 的 {callback} 里崩掉的。再这样就先停用它，\
                     把 crash-reports/{report} 发给它的作者"
                ),
                format!(
                    "Last time the server crashed inside plugin {plugin}, in {callback}. If it \
                     happens again, take the plugin out and send crash-reports/{report} to its author"
                ),
            ),
            None if self.cut => (
                format!(
                    "上次服务器是崩掉的，但报告没写完，看不出当时在跑什么：crash-reports/{report}"
                ),
                format!(
                    "Last time the server crashed, but the report was cut short and does not say what \
                     was running: crash-reports/{report}"
                ),
            ),
            None => (
                format!(
                    "上次服务器是崩掉的，当时没有在跑插件的回调。报告在 crash-reports/{report}"
                ),
                format!(
                    "Last time the server crashed outside any plugin callback. The report is \
                     crash-reports/{report}"
                ),
            ),
        }
    }
}

/// 记下装着哪些插件；插件自己开的线程出事时，只剩这条线索。
/// Remember which plugins are loaded: the only clue when a thread a plugin started goes wrong.
pub(crate) fn set_plugins(ids: &[&str]) {
    let line = Box::new(ids.join(", "));
    LOADED.store(Box::into_raw(line), Ordering::Release);
}

/// 固定大小的缓冲，装不下的丢掉。 / A fixed buffer that drops what does not fit.
struct Note {
    bytes: [u8; 2048],
    len: usize,
}

impl Note {
    fn put(&mut self, text: &[u8]) {
        for &byte in text {
            if let Some(slot) = self.bytes.get_mut(self.len) {
                *slot = byte;
                self.len += 1;
            }
        }
    }

    fn number(&mut self, value: u64, base: u64) {
        let mut digits = [0u8; 20];
        let (mut at, mut rest) = (digits.len(), value);
        loop {
            at -= 1;
            digits[at] = b"0123456789abcdef"[(rest % base) as usize];
            rest /= base;
            if rest == 0 {
                break;
            }
        }
        self.put(&digits[at..]);
    }
}

/// 说明在这里拼。Linux 给信号处理函数的备用栈一共才 8 KB，系统存寄存器就能用掉三四 KB，栈上放不下它。
/// The note is composed here. On Linux a handler's alternate stack has 8 KB in all, and the kernel
/// may spend three or four of them on registers, so the note does not fit there.
struct Desk(UnsafeCell<Note>);
/// 只有抢到 `WRITER` 的线程碰它，一个进程一次。 / Only the thread that won `WRITER` uses it, once.
unsafe impl Sync for Desk {}
static DESK: Desk = Desk(UnsafeCell::new(Note {
    bytes: [0; 2048],
    len: 0,
}));

/// 出了什么错。 / What went wrong.
struct Fault {
    /// `SIGSEGV`、`ACCESS_VIOLATION`；没有名字就写编号。 / Its name, or the number without one.
    name: Option<&'static str>,
    code: u64,
    address: Option<u64>,
}

/// 不在插件回调里时写的那句，下次开服靠它认。 / Written outside callbacks; the next start looks for it.
const OUTSIDE: &str = "This thread was not in a plugin callback";

/// 在处理函数里调：拼好说明，写到文件和标准错误。每个进程只写一次。几条线程同时出事时，后到的等
/// 先到的写完再走，不然它先把进程收掉，说明就没了。
/// Called in the handler: compose the note and write it to the file and standard error, once per
/// process. When several threads fail at once, later ones wait for the first to finish; ending the
/// process earlier would lose the note.
fn write_note(fault: &Fault) {
    let Some(prepared) = PREPARED.get() else {
        return;
    };
    let me = system::thread();
    if let Err(writer) = WRITER.compare_exchange(0, me, Ordering::Relaxed, Ordering::Relaxed) {
        // 是自己的话，就是写的时候又出了错，不用等。最多等两秒。
        // This very thread means that writing failed, so there is nothing to wait for. Two seconds at most.
        for _ in 0..2000 {
            if writer == me || WRITTEN.load(Ordering::Acquire) {
                break;
            }
            system::pause();
        }
        return;
    }
    let note = unsafe { &mut *DESK.0.get() };
    let kind = |note: &mut Note| {
        match fault.name {
            Some(name) => note.put(name.as_bytes()),
            None => {
                note.put(b"0x");
                note.number(fault.code, 16);
            }
        }
        if let Some(address) = fault.address {
            note.put(b" @ 0x");
            note.number(address, 16);
        }
    };
    note.put("---- Bamboo Crash Report ----\n\n服务端出了致命错误，已经退出：".as_bytes());
    kind(note);
    let named = mc_bamboo_plugin::name_running_callback(&mut |plugin, callback| {
        for part in [
            "\n当时正在运行插件 ",
            plugin,
            " 的 ",
            callback,
            "，多半是它的问题。先把它移出 plugins/ 再开服，把这份报告发给它的作者。\n\n\
                 The server hit a fatal error and ended: ",
        ] {
            note.put(part.as_bytes());
        }
        kind(note);
        for part in [
            "\nIt was running plugin ",
            plugin,
            ", callback ",
            callback,
            ", which is most likely at fault. Move it out of plugins/ before starting again and \
                 send this report to its author.\n\nPlugin: ",
            plugin,
            "\nCallback: ",
            callback,
        ] {
            note.put(part.as_bytes());
        }
    });
    if !named {
        note.put(
            "\n这条线程当时没有在跑插件的回调。装了原生插件的话，也可能是插件自己开的线程，\
                 或者它先前写坏了内存。\n\nThe server hit a fatal error and ended: "
                .as_bytes(),
        );
        kind(note);
        note.put(b"\n");
        note.put(OUTSIDE.as_bytes());
        note.put(
            b". With native plugins installed it may still be a thread one of them started, or \
                  memory one of them damaged earlier.\n",
        );
    }
    // 只增不放，指针一直有效。 / Never freed, so the pointer stays valid.
    if let Some(loaded) = unsafe { LOADED.load(Ordering::Acquire).as_ref() } {
        note.put(b"\nPlugins loaded: ");
        note.put(loaded.as_bytes());
    }
    note.put(prepared.tail.as_bytes());
    system::write(&prepared.path, &note.bytes[..note.len]);
    WRITTEN.store(true, Ordering::Release);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_formats_numbers_and_never_overflows() {
        let mut note = Note {
            bytes: [0; 2048],
            len: 0,
        };
        note.number(0, 10);
        note.put(b" ");
        note.number(u64::MAX, 16);
        note.put(b" ");
        note.number(u64::MAX, 10);
        assert_eq!(
            &note.bytes[..note.len],
            b"0 ffffffffffffffff 18446744073709551615"
        );
        note.put(&[b'x'; 5000]);
        assert_eq!(note.len, note.bytes.len());
    }

    /// 在子进程里弄出事，返回它怎么没的和留下的说明。
    /// Fails inside a child process; returns how that ended and the note it left.
    #[cfg(unix)]
    fn crash(test: &str, fail: fn()) -> (Option<i32>, String) {
        use std::os::unix::process::ExitStatusExt as _;
        const CHILD: &str = "TEST_NATIVE_CRASH_DIR";
        if let Some(dir) = std::env::var_os(CHILD) {
            super::super::configure(Path::new(&dir), "test");
            fail();
            std::process::exit(0);
        }
        let dir = std::env::temp_dir().join(format!("bamboo-native-{}", uuid::Uuid::new_v4()));
        let test = format!("diagnostics::native::tests::{test}");
        let run = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &test, "--nocapture"])
            .env(CHILD, &dir)
            .output()
            .unwrap();
        let mut notes = fs::read_dir(&dir).unwrap();
        let note = notes
            .next()
            .map(|note| fs::read(note.unwrap().path()).unwrap());
        assert!(notes.next().is_none());
        fs::remove_dir_all(dir).unwrap();
        let note = String::from_utf8(note.unwrap_or_default()).unwrap();
        (run.status.signal(), note)
    }

    /// 几条线程同时踩坏地址：说明只有一份，而且写完了进程才没。
    /// Several threads touch a bad address at once: one note, finished before the process ends.
    #[cfg(unix)]
    #[test]
    fn threads_failing_together_still_leave_a_whole_note() {
        for _ in 0..if std::env::var_os("TEST_NATIVE_CRASH_DIR").is_some() {
            1
        } else {
            20
        } {
            let (signal, note) = crash("threads_failing_together_still_leave_a_whole_note", || {
                let together = std::sync::Barrier::new(8);
                std::thread::scope(|scope| {
                    for _ in 0..8 {
                        scope.spawn(|| {
                            together.wait();
                            unsafe { std::ptr::without_provenance_mut::<u32>(8).write_volatile(1) };
                        });
                    }
                });
            });
            assert!([libc::SIGSEGV, libc::SIGBUS].contains(&signal.unwrap()));
            assert!(
                note.contains(OUTSIDE) && note.contains("\nProcess: "),
                "{note:?}"
            );
        }
    }

    /// x86 的 `int3` 返回以后接着往下跑，写了「已经退出」就得真的退出。
    /// x86 carries on after `int3`; having written that the server ended, it has to end.
    #[cfg(unix)]
    #[test]
    fn a_breakpoint_ends_the_process() {
        let (signal, note) = crash("a_breakpoint_ends_the_process", || unsafe {
            #[cfg(target_arch = "x86_64")]
            std::arch::asm!("int3");
            #[cfg(target_arch = "aarch64")]
            std::arch::asm!("brk #0");
        });
        assert_eq!(signal, Some(libc::SIGTRAP));
        assert!(note.contains("SIGTRAP"), "{note:?}");
    }

    #[test]
    fn a_report_left_behind_gets_the_usual_name_and_says_who() {
        let dir = std::env::temp_dir().join(format!("bamboo-native-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&dir).unwrap();
        let left = dir.join("native-2026-01-01_00.00.00-7.txt.new");
        fs::write(&left, "fatal\nPlugin: shop\nCallback: on_command\n").unwrap();
        fs::write(dir.join("crash-old-server.txt"), "old").unwrap();
        adopt(&dir);
        let last = last_crash().unwrap();
        let inside = ("shop".to_owned(), "on_command".to_owned());
        assert_eq!(last.inside, Some(inside));
        assert!(!left.exists() && dir.join(&last.report).is_file());
        assert!(last.report.starts_with("crash-") && last.report.ends_with("-server.txt"));
        assert!(last.words().1.contains("inside plugin shop, in on_command"));
        // 没写完的不能说成「没有在跑插件」。 / One cut short must not claim no plugin was running.
        fs::write(&left, "").unwrap();
        adopt(&dir);
        assert!(last_crash().unwrap().words().1.contains("cut short"));
        fs::write(&left, format!("{OUTSIDE}.")).unwrap();
        adopt(&dir);
        assert!(
            last_crash()
                .unwrap()
                .words()
                .1
                .contains("outside any plugin callback")
        );
        fs::remove_dir_all(dir).unwrap();
    }
}
