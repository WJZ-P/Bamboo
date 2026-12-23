//! 回调返回的错误。只有这一次没做成：没提交的修改丢掉，插件照常收下一次回调。panic 才停用插件。
//! 每种回调隔一阵记一条日志，中间压下的并进下一条。
//!
//! Errors returned by callbacks. Only that call failed: its uncommitted edits are dropped and
//! the plugin keeps receiving callbacks; a panic is what disables a plugin. Each kind of
//! callback logs one line per interval, folding the suppressed ones into the next.
use crate::{
    abi::Status,
    runtime::{self, fault::Fault},
    slow::now_millis,
};
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU32, AtomicU64, Ordering},
};

/// 开头几条隔得近，好让写插件的人马上看见；之后拉开，免得线上刷屏。
/// The first lines come close together so an author sees them at once, later ones further
/// apart so a live server is not flooded.
const EARLY_LINES: u32 = 12;
const EARLY_QUIET_MILLIS: u64 = 5_000;
const QUIET_MILLIS: u64 = 60_000;

#[derive(Default)]
struct Quota {
    /// 下一条最早的时刻。 / Earliest next line.
    next: AtomicU64,
    lines: AtomicU32,
    suppressed: AtomicU32,
}

impl Quota {
    /// 该不该记这一条；该记时交回压下的条数。 / Whether to log now, with the suppressed count.
    fn take(&self, now: u64) -> Option<u32> {
        let next = self.next.load(Ordering::Relaxed);
        let quiet = if self.lines.load(Ordering::Relaxed) < EARLY_LINES {
            EARLY_QUIET_MILLIS
        } else {
            QUIET_MILLIS
        };
        if now < next
            || self
                .next
                .compare_exchange(next, now + quiet, Ordering::Relaxed, Ordering::Relaxed)
                .is_err()
        {
            self.suppressed.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        self.lines.fetch_add(1, Ordering::Relaxed);
        Some(self.suppressed.swap(0, Ordering::Relaxed))
    }
}

/// 一个插件的错误，第一次出错时才分配。 / One plugin's errors, allocated on the first one.
pub(crate) struct Errors {
    total: AtomicU64,
    last: Mutex<String>,
    quotas: [Quota; runtime::CALLBACK_COUNT],
}

impl Default for Errors {
    fn default() -> Self {
        Self {
            total: AtomicU64::new(0),
            last: Mutex::default(),
            quotas: std::array::from_fn(|_| Quota::default()),
        }
    }
}

impl Errors {
    pub(crate) fn note(
        &self,
        plugin: &str,
        kind: usize,
        label: Option<&str>,
        status: Status,
        fault: Option<Fault>,
    ) {
        self.total.fetch_add(1, Ordering::Relaxed);
        let Some(suppressed) = self.quotas[kind].take(now_millis()) else {
            return;
        };
        let callback = match label {
            Some(label) => format!("{} {label}", runtime::NAMES[kind]),
            None => runtime::NAMES[kind].to_owned(),
        };
        let last = match &fault {
            Some(fault) => format!("{callback}: {status}; {fault}"),
            None => format!("{callback}: {status}"),
        };
        let cause = runtime::fault::cause(fault);
        tracing::warn!(
            plugin,
            callback,
            %status,
            last_failed_call = cause,
            suppressed,
            "plugin callback returned an error; its pending edits were dropped"
        );
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = last;
    }

    pub(crate) fn total(&self) -> u64 {
        self.total.load(Ordering::Relaxed)
    }

    /// 最近记进日志的那一次。 / The most recent logged error.
    pub(crate) fn last(&self) -> String {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_errors_fold_into_the_next_line_and_space_out() {
        let quota = Quota::default();
        assert_eq!(quota.take(0), Some(0));
        assert_eq!(quota.take(1), None);
        assert_eq!(quota.take(EARLY_QUIET_MILLIS - 1), None);
        assert_eq!(quota.take(EARLY_QUIET_MILLIS), Some(2));
        let mut now = EARLY_QUIET_MILLIS;
        for _ in 2..EARLY_LINES {
            now += EARLY_QUIET_MILLIS;
            assert_eq!(quota.take(now), Some(0));
        }
        now += EARLY_QUIET_MILLIS;
        assert_eq!(
            quota.take(now),
            Some(0),
            "the interval set by the last early line"
        );
        assert_eq!(quota.take(now + QUIET_MILLIS - 1), None);
        assert_eq!(quota.take(now + QUIET_MILLIS), Some(1));
    }
}
