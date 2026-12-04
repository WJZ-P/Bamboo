//! 观察主控已发布的下一刻期限。只在观察线程读时钟。
//! Watch the published master deadline. Only the observing thread reads the clock here.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

const STOPPED: u64 = u64::MAX;

pub(super) struct Watchdog {
    epoch: Instant,
    deadline: Arc<AtomicU64>,
    worker: JoinHandle<()>,
}

impl Watchdog {
    pub(super) fn start(max_ms: i64, epoch: Instant, interval: Duration) -> Option<Self> {
        if max_ms <= 0 {
            return None;
        }
        let deadline = Arc::new(AtomicU64::new(nanos(interval)));
        let shared = deadline.clone();
        // 看门狗线程（和它的 `watchdog-exit`）只看时间、写诊断，不读标签也不读启动表，
        // 所以不绑定。
        // The watchdog thread (and its `watchdog-exit`) only watches the clock and writes
        // diagnostics; it reads neither tags nor startup registries and binds nothing.
        let worker = thread::Builder::new()
            .name("server-watchdog".into())
            .spawn(move || {
                let limit = max_ms.wrapping_mul(1_000_000);
                loop {
                    let next = shared.load(Ordering::Acquire);
                    if next == STOPPED {
                        return;
                    }
                    let late = i128::from(nanos(epoch.elapsed())) - i128::from(next);
                    let remaining = i128::from(limit) - late;
                    if remaining < 0 {
                        // 判定后若期限已经推进或关服已开始，重新读取。
                        // Retry if the deadline moved or shutdown started during the check.
                        if shared
                            .compare_exchange(next, STOPPED, Ordering::AcqRel, Ordering::Acquire)
                            .is_ok()
                        {
                            terminate(late, max_ms);
                        }
                    } else {
                        let wait = Duration::from_nanos(remaining.min(i128::from(i64::MAX)) as u64);
                        thread::park_timeout(wait);
                    }
                }
            })
            .expect("无法启动整服超时检测线程");
        Some(Self {
            epoch,
            deadline,
            worker,
        })
    }

    pub(super) fn publish(&self, next: Instant) {
        self.deadline.store(
            nanos(next.saturating_duration_since(self.epoch)),
            Ordering::Release,
        );
    }
}

fn nanos(duration: Duration) -> u64 {
    duration.as_nanos().min(u128::from(STOPPED - 1)) as u64
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        self.deadline.store(STOPPED, Ordering::Release);
        self.worker.thread().unpark();
    }
}

fn terminate(late_ns: i128, max_ms: i64) -> ! {
    // 即使诊断或退出钩子也卡住，十秒后仍结束进程。
    // Enforce the ten-second fallback even if reporting or an exit hook stalls.
    let fallback = thread::Builder::new()
        .name("watchdog-exit".into())
        .spawn(|| {
            thread::sleep(Duration::from_secs(10));
            force_exit();
        });
    if fallback.is_err() {
        force_exit();
    }
    let message = format!(
        "Server tick exceeded its scheduled deadline by {} ms (max-tick-time={max_ms})",
        late_ns / 1_000_000
    );
    tracing::error!("{message}");
    crate::diagnostics::write_watchdog_report(&message);
    crate::diagnostics::flush_log();
    std::process::exit(1)
}

fn force_exit() -> ! {
    #[cfg(unix)]
    // 立即退出，不执行可能阻塞的用户钩子。该调用不接收指针。
    // Immediate exit bypasses user hooks and takes no pointers.
    unsafe {
        libc::_exit(1)
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
        // 伪句柄始终表示本进程，无需关闭。
        // The pseudo-handle always identifies this process and needs no cleanup.
        unsafe {
            TerminateProcess(GetCurrentProcess(), 1);
        }
        std::process::abort()
    }
    #[cfg(not(any(unix, windows)))]
    std::process::abort()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nonpositive_limits_disable_the_watchdog() {
        for limit in [i64::MIN, -1, 0] {
            assert!(Watchdog::start(limit, Instant::now(), Duration::ZERO).is_none());
        }
    }

    #[test]
    fn master_timeout_writes_a_report_and_exits_one() {
        const CHILD: &str = "TEST_MASTER_WATCHDOG_REPORT_DIR";
        if let Some(dir) = std::env::var_os(CHILD) {
            crate::diagnostics::configure(std::path::Path::new(&dir), "test");
            let epoch = Instant::now();
            let watchdog = Watchdog::start(40, epoch, Duration::from_secs(1)).unwrap();
            watchdog.publish(epoch + Duration::from_millis(80));
            thread::sleep(Duration::from_secs(3));
            panic!("watchdog did not terminate the process");
        }
        let dir = std::env::temp_dir().join(format!("master-watchdog-{}", std::process::id()));
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "world::watchdog::tests::master_timeout_writes_a_report_and_exits_one",
            ])
            .env(CHILD, &dir)
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(1));
        let path = std::fs::read_dir(&dir)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(
            std::fs::read_to_string(&path)
                .unwrap()
                .contains("max-tick-time=40")
        );
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }
}
