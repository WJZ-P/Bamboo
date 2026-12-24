//! 慢回调日志。每种回调每 [`TIMING_SAMPLE`] 次抽一次计时，抽中那次的自身耗时代表这
//! [`TIMING_SAMPLE`] 次。岛每 [`SLOW_WINDOW`] 刻结一次窗，窗里抽中的自身耗时之和
//! 等于这些刻里每刻耗时的估算平均（放大 [`TIMING_SAMPLE`] 倍、再除以同样多的刻），
//! 不用再换算。和就是判定值：超过 [`SLOW_DEBUG_NANOS`] 记 debug，超过
//! [`SLOW_WARN_NANOS`] 记 warn，每个插件每分钟最多一条，其间被压下的窗并进下一条。
//!
//! 和不小于窗里任何一次抽中的实测值，所以抽中的单次回调自己超过门槛时一定判慢；
//! 每刻只回调一次的插件不会因为某一刻抽中而被放大成 32 倍。
//!
//! Slow callback logging. One callback of each kind in [`TIMING_SAMPLE`] is timed and
//! stands for that many calls. An island closes a window every [`SLOW_WINDOW`] ticks; the
//! sum of the sampled exclusive times in the window equals the estimated mean time per
//! tick (scaled up by [`TIMING_SAMPLE`], divided by as many ticks), so the sum is the
//! verdict: above [`SLOW_DEBUG_NANOS`] logs at debug, above [`SLOW_WARN_NANOS`] at warn,
//! at most one line per plugin per minute, with suppressed windows folded into the next.
//! The sum is never below any single sampled call, so a sampled call over a threshold is
//! always reported, and a plugin called once per tick is never inflated 32 times.

use crate::{HookTable, TIMING_SAMPLE};
use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU32, AtomicU64, Ordering},
    },
    time::Instant,
};

/// 统计窗的刻数，和抽样间隔相同。 / Ticks per window, equal to the sampling stride.
pub const SLOW_WINDOW: u32 = TIMING_SAMPLE as u32;
/// 每刻估算超过它记 debug。 / Estimated time per tick above this logs at debug.
pub const SLOW_DEBUG_NANOS: u64 = 2_000_000;
/// 每刻估算超过它记 warn。 / Estimated time per tick above this logs at warn.
pub const SLOW_WARN_NANOS: u64 = 10_000_000;
/// 同一插件两条日志之间至少隔这么多毫秒。 / Minimum spacing between one plugin's lines.
const QUIET_MILLIS: u64 = 60_000;

/// 一个插件的日志配额和被压下的窗。 / One plugin's log quota and suppressed windows.
#[derive(Default)]
pub(crate) struct SlowLog {
    /// 下一条最早的时刻，进程内单调毫秒。 / Earliest next line, monotonic milliseconds.
    next: AtomicU64,
    suppressed: AtomicU32,
    worst: AtomicU64,
}

/// 一条要打出的日志。 / One line to emit.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Line {
    pub warn: bool,
    pub worst: u64,
    pub suppressed: u32,
}

impl SlowLog {
    /// 判定一个超过 debug 门槛的窗。`visible` 回答该级别的日志会不会打出来；
    /// 打不出来的 debug 不占配额，也不并进下一条。
    ///
    /// Judge one window above the debug threshold. `visible` tells whether a line at that
    /// level would be emitted; an invisible debug line neither spends the quota nor folds.
    pub(crate) fn note(
        &self,
        now: u64,
        nanos: u64,
        visible: impl Fn(bool) -> bool,
    ) -> Option<Line> {
        let warn = self.worst.load(Ordering::Relaxed).max(nanos) > SLOW_WARN_NANOS;
        if !visible(warn) {
            return None;
        }
        let next = self.next.load(Ordering::Relaxed);
        if now < next
            || self
                .next
                .compare_exchange(
                    next,
                    now + QUIET_MILLIS,
                    Ordering::Relaxed,
                    Ordering::Relaxed,
                )
                .is_err()
        {
            self.worst.fetch_max(nanos, Ordering::Relaxed);
            self.suppressed.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let worst = self.worst.swap(0, Ordering::Relaxed).max(nanos);
        Some(Line {
            warn: worst > SLOW_WARN_NANOS,
            worst,
            suppressed: self.suppressed.swap(0, Ordering::Relaxed),
        })
    }
}

pub(crate) fn now_millis() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    u64::try_from(EPOCH.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
}

impl HookTable {
    /// 岛结一次窗：`sampled` 是窗里抽中的该插件回调的自身耗时之和（纳秒），即每刻耗时
    /// 的估算平均。超过门槛时按配额记日志。
    ///
    /// An island closed a window: `sampled` is the plugin's sampled exclusive callback
    /// time in it, the estimated mean per tick. Logs within quota above the thresholds.
    pub fn note_window(&self, plugin: usize, island: &dyn std::fmt::Display, sampled: u64) {
        if sampled <= SLOW_DEBUG_NANOS {
            return;
        }
        let Some(p) = self.plugins().get(plugin) else {
            return;
        };
        let visible = |warn: bool| {
            if warn {
                tracing::enabled!(tracing::Level::WARN)
            } else {
                tracing::enabled!(tracing::Level::DEBUG)
            }
        };
        let Some(line) = p.slow.note(now_millis(), sampled, visible) else {
            return;
        };
        let ms = |nanos: u64| nanos as f64 / 1e6;
        if line.warn {
            tracing::warn!(
                plugin = p.id(),
                %island,
                suppressed = line.suppressed,
                "plugin callbacks took an estimated {:.2} ms per tick over {SLOW_WINDOW} ticks (worst window {:.2} ms)",
                ms(sampled),
                ms(line.worst),
            );
        } else {
            tracing::debug!(
                plugin = p.id(),
                %island,
                suppressed = line.suppressed,
                "plugin callbacks took an estimated {:.2} ms per tick over {SLOW_WINDOW} ticks (worst window {:.2} ms)",
                ms(sampled),
                ms(line.worst),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;

    #[test]
    fn one_line_per_minute_folds_the_suppressed_windows() {
        let log = SlowLog::default();
        let all = |_| true;
        assert_eq!(
            log.note(0, 3 * MS, all),
            Some(Line {
                warn: false,
                worst: 3 * MS,
                suppressed: 0
            })
        );
        // 一分钟内的窗都压下，最慢的一个决定下一条的级别。
        // Windows within the minute are held; the worst sets the next line's level.
        assert_eq!(log.note(1_000, 12 * MS, all), None);
        assert_eq!(log.note(59_999, 4 * MS, all), None);
        assert_eq!(
            log.note(60_000, 3 * MS, all),
            Some(Line {
                warn: true,
                worst: 12 * MS,
                suppressed: 2
            })
        );
        assert_eq!(log.note(60_001, 30 * MS, all), None);
        assert_eq!(
            log.note(120_000, 5 * MS, all),
            Some(Line {
                warn: true,
                worst: 30 * MS,
                suppressed: 1
            })
        );
    }

    #[test]
    fn an_invisible_debug_line_spends_no_quota() {
        let log = SlowLog::default();
        let warn_only = |warn| warn;
        assert_eq!(log.note(0, 3 * MS, warn_only), None);
        assert_eq!(
            log.note(10, 11 * MS, warn_only),
            Some(Line {
                warn: true,
                worst: 11 * MS,
                suppressed: 0
            })
        );
        // 被压下的 debug 窗打不出来，也不记进下一条。
        // A held debug window is invisible and not folded in.
        assert_eq!(log.note(20, 3 * MS, warn_only), None);
        assert_eq!(
            log.note(60_010, 10 * MS + 1, warn_only),
            Some(Line {
                warn: true,
                worst: 10 * MS + 1,
                suppressed: 0
            })
        );
    }
}
