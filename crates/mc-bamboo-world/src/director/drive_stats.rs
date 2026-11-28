//! 只编进基准的派单计数：一次 `drive` 里有多少任务被写范围互斥挡住、挡了多久。
//!
//! Benchmark-only dispatch counters: how many tasks a `drive` left blocked by
//! the write-range exclusion and for how long.

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use super::state::TaskId;

/// 派单计数的快照。次数都是累计值，`*_now` 是最近一次 `drive` 结束时的值。
///
/// A snapshot of the dispatch counters. Counts are cumulative; `*_now` is the
/// value at the end of the latest `drive`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DriveStats {
    /// `drive` 的调用次数。
    /// Number of `drive` calls.
    pub drives: u64,
    /// 派单循环里因写范围相交被跳过的次数（同一任务每次 `drive` 至多一次）。
    /// Skips in the dispatch loop caused by overlapping write ranges (at most
    /// one per task per `drive`).
    pub write_deferrals: u64,
    /// 派单循环里因每玩家配额被跳过的次数。
    /// Skips in the dispatch loop caused by the per-player quota.
    pub quota_deferrals: u64,
    /// 一次 `drive` 用完 `MAX_SKIPS_PER_DRIVE` 提前收工的次数。
    /// Drives that stopped early after `MAX_SKIPS_PER_DRIVE` skips.
    pub skip_limit_hits: u64,
    /// 结束时还有任务被写范围挡着的 `drive` 次数。
    /// Drives that ended with at least one write-blocked task.
    pub drives_left_blocked: u64,
    /// 被写范围挡住的时段数（一个任务从被挡到放行算一段）。
    /// Blocked intervals: one per task from its first block to its release.
    pub write_blocked_intervals: u64,
    /// 这些时段的墙钟总和。
    /// Total wall-clock time of those intervals.
    pub write_blocked_wait: Duration,
    /// 最近一次 `drive` 结束时被写范围挡着的任务数，以及历史最大值。
    /// Write-blocked tasks at the end of the latest `drive`, and the peak.
    pub write_blocked_now: usize,
    pub write_blocked_peak: usize,
    /// 最近一次 `drive` 结束时在途的 `features` 任务数，以及历史最大值。
    /// `features` tasks in flight at the end of the latest `drive`, and the peak.
    pub features_in_flight_now: usize,
    pub features_in_flight_peak: usize,
}

/// 计数器本体：除快照外还记着每个被挡任务从什么时候开始被挡。
///
/// The meter: the snapshot plus when each blocked task was first blocked.
#[derive(Debug, Default)]
pub(super) struct DriveMeter {
    stats: DriveStats,
    blocked_since: HashMap<TaskId, Instant>,
    features_in_flight: HashSet<TaskId>,
}

impl DriveMeter {
    pub(super) fn stats(&self) -> DriveStats {
        self.stats
    }

    pub(super) fn write_deferred(&mut self) {
        self.stats.write_deferrals += 1;
    }

    pub(super) fn quota_deferred(&mut self) {
        self.stats.quota_deferrals += 1;
    }

    pub(super) fn skip_limit_hit(&mut self) {
        self.stats.skip_limit_hits += 1;
    }

    /// 一个任务派出去了；`features` 表示它是 `features` 阶段的生成任务。
    /// A task was submitted; `features` marks a `features` generation task.
    pub(super) fn submitted(&mut self, id: TaskId, features: bool) {
        if features {
            self.features_in_flight.insert(id);
        }
    }

    /// 一次 `drive` 结束：`blocked` 是此刻只被写范围挡着的待派任务，
    /// `in_flight` 判断一个任务是否仍在途。
    ///
    /// The end of one `drive`: `blocked` holds the pending tasks that only the
    /// write range holds back now and `in_flight` tells whether a task still is.
    pub(super) fn drive_finished(
        &mut self,
        blocked: &HashSet<TaskId>,
        in_flight: impl Fn(TaskId) -> bool,
        now: Instant,
    ) {
        self.stats.drives += 1;
        let stats = &mut self.stats;
        self.blocked_since.retain(|id, since| {
            if blocked.contains(id) {
                return true;
            }
            stats.write_blocked_wait += now - *since;
            false
        });
        for &id in blocked {
            self.blocked_since.entry(id).or_insert_with(|| {
                stats.write_blocked_intervals += 1;
                now
            });
        }
        stats.write_blocked_now = blocked.len();
        stats.write_blocked_peak = stats.write_blocked_peak.max(blocked.len());
        if !blocked.is_empty() {
            stats.drives_left_blocked += 1;
        }
        self.features_in_flight.retain(|&id| in_flight(id));
        stats.features_in_flight_now = self.features_in_flight.len();
        stats.features_in_flight_peak = stats
            .features_in_flight_peak
            .max(self.features_in_flight.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_interval_runs_from_the_first_block_to_the_release() {
        let t0 = Instant::now();
        let at = |ms| t0 + Duration::from_millis(ms);
        let mut meter = DriveMeter::default();
        meter.drive_finished(&HashSet::from([7, 9]), |_| false, at(0));
        meter.drive_finished(&HashSet::from([7]), |_| false, at(4));
        meter.drive_finished(&HashSet::new(), |_| false, at(10));
        let stats = meter.stats();
        assert_eq!(stats.drives, 3);
        assert_eq!(stats.drives_left_blocked, 2);
        assert_eq!(stats.write_blocked_intervals, 2);
        assert_eq!(stats.write_blocked_wait, Duration::from_millis(14));
        assert_eq!((stats.write_blocked_now, stats.write_blocked_peak), (0, 2));
    }

    #[test]
    fn features_in_flight_follow_the_in_flight_table() {
        let mut meter = DriveMeter::default();
        meter.submitted(1, true);
        meter.submitted(2, true);
        meter.submitted(3, false);
        meter.drive_finished(&HashSet::new(), |_| true, Instant::now());
        meter.drive_finished(&HashSet::new(), |id| id == 2, Instant::now());
        let stats = meter.stats();
        assert_eq!(stats.features_in_flight_peak, 2);
        assert_eq!(stats.features_in_flight_now, 1);
    }
}
