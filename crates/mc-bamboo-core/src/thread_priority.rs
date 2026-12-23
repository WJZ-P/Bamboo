//! 每刻都要等的线程和后台计算线程的调度优先级。
//!
//! 官方 `MinecraftServer.spin` 在 `Runtime.availableProcessors() > 4` 时把服务端主线程设成
//! Java 优先级 8（Windows 上的 JVM 映射成 `THREAD_PRIORITY_ABOVE_NORMAL`；Linux 上的 JVM
//! 缺省不理会线程优先级），区块生成用的后台线程池保持普通优先级。Bamboo 一刻的活分在
//! 世界（主控）线程、岛的 tick 线程、Director 线程和实体工作池几条线程上，主控每刻都要等
//! 它们，所以这几条一起提高；区块计算池、存盘 IO 和网络线程保持普通优先级，和官方的
//! 后台线程一样（Linux 上反过来，见下）。
//!
//! 只改调度的先后，不改谁做什么、做多少：CPU 闲着时没有任何区别；CPU 被同机的客户端、
//! 别的程序或者自己的区块生成占满时，这几条线程醒来能先排上，开始时刻不再被拖后几十毫秒。
//!
//! - macOS：`QOS_CLASS_USER_INTERACTIVE`（系统给交互线程的那一档，也优先排到性能核上，
//!   定时器唤醒的合并余量也最小）。
//! - Windows：`THREAD_PRIORITY_HIGHEST`，比官方在 Windows 上的 `ABOVE_NORMAL` 再高一档。只高一档时，
//!   生成线程占满 CPU 的情况下开刻晚到的 p95 是 2–5 ms；和生成线程隔开两档后是 1 ms 以内，生成吞吐
//!   不变（`docs/unified-scheduling-design.md` 第 5 节的同轮交替对比）。把生成线程降一档也能隔开
//!   两档，但同机别的普通优先级程序占满 CPU 时生成会被饿住，所以选提这一边。
//! - Linux：普通用户没法调高，反过来把区块计算池的线程调低（[`lower_background_thread`]，nice 加
//!   5）。内核按权重分 CPU：同时想跑时一条生成线程拿到的大约是
//!   别的线程的三分之一，不会饿死，所以等它手里锁的线程也只是多等一会儿。2 到 4 核的机器上生成
//!   线程占满 CPU 时，每刻要等的线程和网络线程先排上。没有在 Linux 上实测过。
//! - 其它平台：不改。
//!
//! Scheduling priority for the threads every tick waits on and for background compute threads.
//!
//! The official `MinecraftServer.spin` sets the server thread to Java priority 8 when
//! `Runtime.availableProcessors() > 4` (the JVM maps that to `THREAD_PRIORITY_ABOVE_NORMAL`
//! on Windows and ignores thread priorities on Linux by default), while the background pool
//! generating chunks stays at normal priority. Bamboo spreads one tick over the world
//! (master) thread, the island tick threads, the Director thread and the entity worker pool,
//! and the master waits for all of them every tick, so they are raised together; the chunk
//! compute pool, storage IO and network threads stay at normal priority like the official
//! background threads (the other way round on Linux, see below).
//!
//! Only the scheduling order changes, not who does what or how much: with idle CPUs nothing
//! differs; with the CPUs saturated by a client on the same machine, other programs or our
//! own chunk generation, these threads get scheduled first when they wake, so tick starts
//! are no longer pushed back by tens of milliseconds.
//!
//! - macOS: `QOS_CLASS_USER_INTERACTIVE` (the class for interactive threads; it also prefers
//!   performance cores and gets the smallest timer coalescing leeway).
//! - Windows: `THREAD_PRIORITY_HIGHEST`, one step above the official server's `ABOVE_NORMAL`
//!   there. One step alone leaves tick starts 2-5 ms late at p95 while generation saturates the
//!   CPUs; two steps between these threads and the generation threads bring that under 1 ms
//!   with the same generation throughput (same-round alternation in
//!   `docs/unified-scheduling-design.md` section 5). Lowering the generation threads one step
//!   gives the same gap, but then other normal-priority programs on the machine starve
//!   generation when they saturate the CPUs, so this side is raised instead.
//! - Linux: an unprivileged user cannot raise a thread, so the chunk compute pool's threads are
//!   lowered instead ([`lower_background_thread`], nice plus 5). The kernel shares the CPU
//!   by weight: a generation thread gets about a third of what another thread does while both
//!   want to run. It is never starved, so a thread waiting for a lock it holds only waits a
//!   little longer. On 2 to 4 cores saturated by generation, the threads every
//!   tick waits on and the network threads get scheduled first. Not measured on Linux.
//! - Other platforms: unchanged.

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
        GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST,
    };
    // SAFETY: `GetCurrentThread` 返回调用线程的伪句柄，不用关；只改它自己的优先级。
    // SAFETY: `GetCurrentThread` returns the calling thread's pseudo handle (never closed);
    // only that thread's own priority changes.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST) != 0 }
}

#[cfg(not(any(target_vendor = "apple", windows)))]
fn raise_current() -> bool {
    false
}

/// 后台计算线程在 Linux 上比进程的 nice 高多少。
/// How far above the process's nice value background compute threads sit on Linux.
#[cfg(target_os = "linux")]
const BACKGROUND_NICE: libc::c_int = 5;

/// 把当前线程标成后台计算线程，CPU 不够时让别的线程先跑。在这条线程自己开头调一次；系统
/// 拒绝就照常跑。只在 Linux 上有动作：别的平台靠提高每刻要等的线程拉开差距，见模块注释。
///
/// Mark the current thread as background compute, letting others run first when the CPU is
/// short. Call once at the start of the thread itself; if the system refuses, it runs as usual.
/// Acts on Linux only: elsewhere the gap comes from raising the threads every tick waits on,
/// see the module docs.
pub fn lower_background_thread() {
    // Linux 的 nice 是每条线程各自的，不影响进程里别的线程；别的 Unix 上是整个进程的，不能调。
    // On Linux the nice value belongs to the calling thread alone; on other Unixes it is the
    // whole process's and must not be touched.
    // SAFETY: 只改调用线程自己的 nice，不碰任何内存。
    // SAFETY: changes only the calling thread's own nice value; touches no memory.
    #[cfg(target_os = "linux")]
    unsafe {
        libc::nice(BACKGROUND_NICE);
    }
}

/// 把当前线程降成「闲着才跑」：没有谁在等的活，比如给界面画世界地图。处理器和磁盘都先让给别的线程。
/// 在这条线程自己开头调一次；系统拒绝就照常跑。
///
/// - macOS：`QOS_CLASS_UTILITY`，读写磁盘也排在后面。
/// - Windows：后台模式，处理器、磁盘和内存都降。
/// - Linux：nice 加 15；内核缺省按 nice 定读写的先后，磁盘也一起降了。没有在 Linux 上实测过。
///
/// Lower the current thread to run when nothing else wants to, for work nobody waits on such as
/// drawing the world map for the UI. Others get the CPU and the disk first. Call once at the start
/// of the thread itself; if the system refuses, it runs as usual.
///
/// - macOS: `QOS_CLASS_UTILITY`, which also puts its disk access behind.
/// - Windows: background mode, lowering CPU, disk and memory priority.
/// - Linux: nice plus 15; by default the kernel derives the I/O priority from it, so the disk
///   follows. Not measured on Linux.
pub fn yield_to_everyone() {
    // SAFETY: 三种都只改调用线程自己的优先级，不碰任何内存。
    // SAFETY: each changes only the calling thread's own priority; none touches memory.
    #[cfg(target_vendor = "apple")]
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        };
        SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
    }
    #[cfg(target_os = "linux")]
    unsafe {
        libc::nice(15);
    }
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

    /// 调低只落在那一条线程上，起它的线程和进程不受影响。
    /// Lowering touches that one thread only, not its spawner or the process.
    #[cfg(target_os = "linux")]
    #[test]
    fn lowering_a_thread_leaves_the_others_alone() {
        // SAFETY: 只读调用线程的 nice。 / SAFETY: only reads the calling thread's nice value.
        let nice = || unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
        let before = nice();
        let lowered = std::thread::spawn(move || {
            lower_background_thread();
            nice()
        })
        .join()
        .expect("thread runs");
        assert_eq!(lowered, (before + BACKGROUND_NICE).min(19));
        assert_eq!(nice(), before);
    }
}
