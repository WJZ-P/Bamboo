//! 每刻都要等的线程的调度优先级。
//!
//! 官方 `MinecraftServer.spin` 在 `Runtime.availableProcessors() > 4` 时把服务端主线程设成
//! Java 优先级 8（Windows 上的 JVM 映射成 `THREAD_PRIORITY_ABOVE_NORMAL`；Linux 上的 JVM
//! 缺省不理会线程优先级），区块生成用的后台线程池保持普通优先级。Bamboo 一刻的活分在
//! 世界（主控）线程、岛的 tick 线程、Director 线程和实体工作池几条线程上，主控每刻都要等
//! 它们，所以这几条一起提一档；区块计算池、存盘 IO 和网络线程保持普通优先级，和官方的
//! 后台线程一样。
//!
//! 只改调度的先后，不改谁做什么、做多少：CPU 闲着时没有任何区别；CPU 被同机的客户端、
//! 别的程序或者自己的区块生成占满时，这几条线程醒来能先排上，开始时刻不再被拖后几十毫秒。
//!
//! - macOS：`QOS_CLASS_USER_INTERACTIVE`（系统给交互线程的那一档，也优先排到性能核上，
//!   定时器唤醒的合并余量也最小）。
//! - Windows：`THREAD_PRIORITY_ABOVE_NORMAL`，和官方在 Windows 上的效果相同。
//! - 其它平台（Linux 等）：不改，和官方 JVM 的缺省一样（普通用户也没法调高）。
//!
//! Scheduling priority for the threads every tick waits on.
//!
//! The official `MinecraftServer.spin` sets the server thread to Java priority 8 when
//! `Runtime.availableProcessors() > 4` (the JVM maps that to `THREAD_PRIORITY_ABOVE_NORMAL`
//! on Windows and ignores thread priorities on Linux by default), while the background pool
//! generating chunks stays at normal priority. Bamboo spreads one tick over the world
//! (master) thread, the island tick threads, the Director thread and the entity worker pool,
//! and the master waits for all of them every tick, so they are raised together; the chunk
//! compute pool, storage IO and network threads stay at normal priority like the official
//! background threads.
//!
//! Only the scheduling order changes, not who does what or how much: with idle CPUs nothing
//! differs; with the CPUs saturated by a client on the same machine, other programs or our
//! own chunk generation, these threads get scheduled first when they wake, so tick starts
//! are no longer pushed back by tens of milliseconds.
//!
//! - macOS: `QOS_CLASS_USER_INTERACTIVE` (the class for interactive threads; it also prefers
//!   performance cores and gets the smallest timer coalescing leeway).
//! - Windows: `THREAD_PRIORITY_ABOVE_NORMAL`, the same effect as the official server there.
//! - Other platforms (Linux and the rest): unchanged, like the official JVM's default (an
//!   unprivileged user could not raise it anyway).

use std::sync::OnceLock;

/// 官方 `spin` 的门槛：核数超过这么多才提优先级，少核的机器把余量留给同机的其它程序。
/// The official `spin` threshold: raise only above this many cores, leaving small machines'
/// headroom to the other programs on them.
const MIN_CORES_EXCLUSIVE: usize = 4;

/// 这台机器上要不要提（只算一次）。
/// Whether to raise on this machine (computed once).
fn wanted() -> bool {
    static WANTED: OnceLock<bool> = OnceLock::new();
    *WANTED.get_or_init(|| {
        std::thread::available_parallelism().map_or(0, std::num::NonZeroUsize::get)
            > MIN_CORES_EXCLUSIVE
    })
}

/// 把当前线程提成「每刻都要等的线程」。在这条线程自己开头调一次；返回真正改了没有
/// （核数不够、平台不支持或者系统拒绝时为 `false`，线程照常跑）。
///
/// Raise the current thread as one every tick waits on. Call once at the start of the
/// thread itself; returns whether it was changed (`false` with too few cores, on an
/// unsupported platform or when the system refuses; the thread runs as usual).
pub fn raise_tick_thread() -> bool {
    wanted() && raise_current()
}

#[cfg(target_vendor = "apple")]
fn raise_current() -> bool {
    // SAFETY: 只改调用线程自己的 QoS，不碰任何内存。
    // SAFETY: changes only the calling thread's own QoS class; touches no memory.
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_USER_INTERACTIVE, 0) == 0
    }
}

#[cfg(windows)]
fn raise_current() -> bool {
    use windows_sys::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL,
    };
    // SAFETY: `GetCurrentThread` 返回调用线程的伪句柄，不用关；只改它自己的优先级。
    // SAFETY: `GetCurrentThread` returns the calling thread's pseudo handle (never closed);
    // only that thread's own priority changes.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL) != 0 }
}

#[cfg(not(any(target_vendor = "apple", windows)))]
fn raise_current() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 提优先级的线程照常跑完；结果只取决于核数门槛和平台。
    /// A raised thread runs to completion as usual; the result depends only on the core
    /// threshold and the platform.
    #[test]
    fn raising_a_thread_keeps_it_running() {
        let raised = std::thread::spawn(raise_tick_thread)
            .join()
            .expect("thread runs");
        let supported = cfg!(any(target_vendor = "apple", windows));
        assert_eq!(raised, supported && wanted());
    }
}
