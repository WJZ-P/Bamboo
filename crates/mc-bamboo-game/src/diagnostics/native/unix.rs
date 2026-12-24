//! Linux 和 macOS：`sigaction`。这里调的都在 POSIX 的异步信号安全清单里。
//! Linux and macOS: `sigaction`. Everything called here is on POSIX's async-signal-safe list.
use std::{
    ffi::CString,
    mem::{MaybeUninit, zeroed},
    os::unix::ffi::OsStrExt as _,
    path::Path,
    sync::OnceLock,
};

use libc::{c_int, c_void, siginfo_t};

use super::Fault;

pub(super) type NotePath = CString;

/// 坏地址、坏指令、除以零，还有 C 的 `abort`（断言失败、没人接的 C++ 异常也走它）。
/// Bad addresses and instructions, division by zero, and C's `abort`, which failed assertions and
/// uncaught C++ exceptions end in.
const FATAL: [(c_int, &str); 6] = [
    (libc::SIGSEGV, "SIGSEGV"),
    (libc::SIGBUS, "SIGBUS"),
    (libc::SIGILL, "SIGILL"),
    (libc::SIGFPE, "SIGFPE"),
    (libc::SIGTRAP, "SIGTRAP"),
    (libc::SIGABRT, "SIGABRT"),
];

/// 原来的处理函数。标准库靠它报「栈溢出」，写完说明要接着用。
/// The previous handlers. The standard library reports stack overflows through them, so they take
/// over once the note is written.
static BEFORE: OnceLock<[Option<libc::sigaction>; FATAL.len()]> = OnceLock::new();

pub(super) fn note_path(path: &Path) -> Option<NotePath> {
    CString::new(path.as_os_str().as_bytes()).ok()
}

pub(super) fn register() {
    let before = FATAL.map(|(signal, _)| unsafe {
        let mut action: libc::sigaction = zeroed();
        action.sa_sigaction = handler as *const () as usize;
        // 备用栈由标准库给它开的每条线程备好，栈溢出时也有地方跑。
        // The standard library gives each of its threads an alternate stack, so this runs even
        // after a stack overflow.
        action.sa_flags = libc::SA_SIGINFO | libc::SA_ONSTACK | libc::SA_NODEFER;
        libc::sigemptyset(&mut action.sa_mask);
        let mut old = MaybeUninit::<libc::sigaction>::uninit();
        let done = libc::sigaction(signal, &action, old.as_mut_ptr()) == 0;
        done.then(|| old.assume_init())
    });
    let _ = BEFORE.set(before);
}

unsafe extern "C" fn handler(signal: c_int, info: *mut siginfo_t, _: *mut c_void) {
    unsafe {
        let index = FATAL.iter().position(|&(fatal, _)| fatal == signal);
        let old = index.and_then(|index| BEFORE.get()?[index]);
        let default = || {
            let mut action: libc::sigaction = zeroed();
            action.sa_sigaction = libc::SIG_DFL;
            action
        };
        // 正常的出错由硬件引起，编号是小正数；`kill`、`abort` 发来的不是。
        // Real faults come from the hardware and have small positive codes, unlike `kill` and
        // `abort`.
        let fault = !info.is_null() && matches!((*info).si_code, 1..0x1_0000);
        watch(true);
        super::write_note(&Fault {
            name: index.map(|index| FATAL[index].1),
            code: signal as u64,
            address: (fault && signal != libc::SIGABRT).then(|| (*info).si_addr() as u64),
        });
        watch(false);
        // 写完才把原来的换回去：同时出错的别的线程也得先来这里等。写的时候自己又出错，会马上走到
        // 这一步，不会绕圈。
        // The previous handler returns only after the note, so that threads failing meanwhile come
        // here and wait. A fault while writing gets to this point at once and does not go in circles.
        libc::sigaction(signal, &old.unwrap_or_else(default), std::ptr::null_mut());
        // 硬件的错返回以后同一条指令会再错一次，由原来的处理函数收场。别人发来的不会再来，x86 的
        // `int3` 返回以后也接着往下跑，这两种自己再发一次，用系统缺省的做法终止。
        // After a hardware fault returning runs the same instruction again and the previous handler
        // takes over. A signal that was sent does not come back, and x86 continues after `int3`, so
        // these are sent again with the system's default.
        if !fault || signal == libc::SIGTRAP {
            libc::sigaction(signal, &default(), std::ptr::null_mut());
            libc::raise(signal);
        }
    }
}

/// 万一上面卡住（内存分配器正锁着时出的错，又有系统库去碰它），五秒后照样终止。
/// Should the above get stuck, say on an allocator lock held at the fault, end after five seconds.
unsafe fn watch(on: bool) {
    unsafe {
        if on {
            let mut action: libc::sigaction = zeroed();
            action.sa_sigaction = libc::SIG_DFL;
            libc::sigaction(libc::SIGALRM, &action, std::ptr::null_mut());
            let mut alarm = MaybeUninit::<libc::sigset_t>::uninit();
            libc::sigemptyset(alarm.as_mut_ptr());
            libc::sigaddset(alarm.as_mut_ptr(), libc::SIGALRM);
            libc::pthread_sigmask(libc::SIG_UNBLOCK, alarm.as_ptr(), std::ptr::null_mut());
        }
        libc::alarm(if on { 5 } else { 0 });
    }
}

pub(super) fn thread() -> usize {
    unsafe { libc::pthread_self() as usize }
}

/// 等一毫秒；`thread::sleep` 不在信号安全清单里，`poll` 在。
/// Wait a millisecond; `poll` is on the signal-safe list, `thread::sleep` is not.
pub(super) fn pause() {
    unsafe { libc::poll(std::ptr::null_mut(), 0, 1) };
}

/// 先写文件：标准错误是管道或控制台，可能没人读而堵住。
/// The file goes first: standard error is a pipe or console and may be stuck without a reader.
pub(super) fn write(path: &NotePath, note: &[u8]) {
    unsafe {
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC | libc::O_CLOEXEC;
        let file = libc::open(path.as_ptr(), flags, 0o644 as libc::c_uint);
        if file >= 0 {
            all(file, note);
            libc::close(file);
        }
        all(libc::STDERR_FILENO, note);
    }
}

unsafe fn all(file: c_int, mut rest: &[u8]) {
    while !rest.is_empty() {
        let wrote = unsafe { libc::write(file, rest.as_ptr().cast(), rest.len()) };
        match usize::try_from(wrote) {
            Ok(wrote @ 1..) => rest = &rest[wrote..],
            _ => return,
        }
    }
}
