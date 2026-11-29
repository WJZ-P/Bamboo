//! 只编进基准的派单计数：`drive` 跑了几次、配额挡了几次、同时在途多少个 `features`。
//!
//! Benchmark-only dispatch counters: `drive` calls, quota skips and how many
//! `features` tasks are in flight at once.

use std::collections::HashSet;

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
    /// 派单循环里因每玩家配额被跳过的次数。
    /// Skips in the dispatch loop caused by the per-player quota.
    pub quota_deferrals: u64,
    /// 一次 `drive` 用完 `MAX_SKIPS_PER_DRIVE` 提前收工的次数。
    /// Drives that stopped early after `MAX_SKIPS_PER_DRIVE` skips.
    pub skip_limit_hits: u64,
    /// 最近一次 `drive` 结束时在途的 `features` 任务数，以及历史最大值。
    /// `features` tasks in flight at the end of the latest `drive`, and the peak.
    pub features_in_flight_now: usize,
    pub features_in_flight_peak: usize,
}

/// 计数器本体：除快照外还记着哪些在途任务是 `features`。
///
/// The meter: the snapshot plus which in-flight tasks are `features` tasks.
#[derive(Debug, Default)]
pub(super) struct DriveMeter {
    stats: DriveStats,
    features_in_flight: HashSet<TaskId>,
}

impl DriveMeter {
    pub(super) fn stats(&self) -> DriveStats {
        self.stats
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

    /// 一次 `drive` 结束；`in_flight` 判断一个任务是否仍在途。
    /// The end of one `drive`; `in_flight` tells whether a task still is.
    pub(super) fn drive_finished(&mut self, in_flight: impl Fn(TaskId) -> bool) {
        self.stats.drives += 1;
        self.features_in_flight.retain(|&id| in_flight(id));
        self.stats.features_in_flight_now = self.features_in_flight.len();
        self.stats.features_in_flight_peak = self
            .stats
            .features_in_flight_peak
            .max(self.features_in_flight.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn features_in_flight_follow_the_in_flight_table() {
        let mut meter = DriveMeter::default();
        meter.submitted(1, true);
        meter.submitted(2, true);
        meter.submitted(3, false);
        meter.drive_finished(|_| true);
        meter.drive_finished(|id| id == 2);
        let stats = meter.stats();
        assert_eq!(stats.drives, 2);
        assert_eq!(stats.features_in_flight_peak, 2);
        assert_eq!(stats.features_in_flight_now, 1);
    }
}
