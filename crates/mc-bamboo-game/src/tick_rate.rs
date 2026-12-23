//! 全服节拍由主控推进，每个岛只读本刻的快照。
//! The master advances the server clock and publishes one tick decision to its islands.

use std::time::{Duration, Instant};

use mc_bamboo_protocol::packet::play::{TickingState, TickingStep};
use mc_bamboo_protocol::text::Component;

/// 岛的一刻读到的速率、剩余步数和已经锁存的模拟决定。
/// Rate, remaining steps and latched simulation decision for an island tick.
#[derive(Clone, Copy)]
pub(crate) struct TickSnapshot {
    pub(crate) state: TickingState,
    pub(crate) step: TickingStep,
    pub(crate) runs_normally: bool,
}

struct Sprint {
    scheduled: i32,
    remaining: i32,
    elapsed: Duration,
    was_frozen: bool,
    started: Option<Instant>,
}

/// 服务器权威的节拍状态和最近一百刻耗时。
/// Authoritative server clock and last hundred tick durations.
pub(crate) struct ServerTickRateManager {
    pub(crate) snapshot: TickSnapshot,
    pub(crate) interval: Duration,
    sprint: Option<Sprint>,
    times: [u64; 100],
    samples: usize,
    ticks_until_autosave: i32,
}

impl Default for ServerTickRateManager {
    fn default() -> Self {
        Self {
            snapshot: TickSnapshot {
                state: TickingState {
                    rate: 20.0,
                    frozen: false,
                },
                step: TickingStep(0),
                runs_normally: true,
            },
            interval: Duration::from_millis(50),
            sprint: None,
            times: [0; 100],
            samples: 0,
            ticks_until_autosave: 6000,
        }
    }
}

impl ServerTickRateManager {
    pub(crate) fn set_rate(&mut self, rate: f32, server_ticks: i32) {
        self.snapshot.state.rate = rate;
        self.interval = Duration::from_nanos((1e9 / f64::from(rate)) as u64);
        self.ticks_until_autosave = self
            .ticks_until_autosave
            .min(self.autosave_interval(server_ticks));
    }

    /// 最近一百刻的平均和最长。 / Mean and longest of the last hundred ticks.
    pub(crate) fn recent(&self) -> (Duration, Duration) {
        let times = &self.times[..self.samples.min(self.times.len())];
        let mean = times.iter().sum::<u64>() / times.len().max(1) as u64;
        let peak = times.iter().copied().max().unwrap_or(0);
        (Duration::from_nanos(mean), Duration::from_nanos(peak))
    }

    fn average_nanos(&self, server_ticks: i32) -> u64 {
        self.times.iter().sum::<u64>() / server_ticks.clamp(1, 100) as u64
    }

    fn autosave_interval(&self, server_ticks: i32) -> i32 {
        let rate = if self.sprinting() {
            1e9_f32 / (self.average_nanos(server_ticks) + 1) as f32
        } else {
            self.snapshot.state.rate
        };
        autosave_ticks(rate)
    }

    pub(crate) fn reset_autosave(&mut self, server_ticks: i32) {
        self.ticks_until_autosave = self.autosave_interval(server_ticks);
    }

    pub(crate) fn autosave_due(&mut self, server_ticks: i32) -> bool {
        self.ticks_until_autosave -= 1;
        if self.ticks_until_autosave > 0 {
            return false;
        }
        self.reset_autosave(server_ticks);
        true
    }

    pub(crate) fn tick(&mut self) {
        self.snapshot.runs_normally = !self.snapshot.state.frozen || self.snapshot.step.0 > 0;
        if self.snapshot.step.0 > 0 {
            self.snapshot.step.0 -= 1;
        }
    }

    pub(crate) fn start_sprint(&mut self, ticks: i32) -> bool {
        let replacing = self.can_stop_sprint();
        self.sprint = Some(Sprint {
            scheduled: ticks,
            remaining: ticks,
            elapsed: Duration::ZERO,
            was_frozen: self.snapshot.state.frozen,
            started: None,
        });
        self.snapshot.state.frozen = false;
        replacing
    }

    pub(crate) fn sprinting(&self) -> bool {
        self.sprint.is_some()
    }

    pub(crate) fn can_stop_sprint(&self) -> bool {
        self.sprint.as_ref().is_some_and(|s| s.remaining > 0)
    }

    pub(crate) fn start_sprint_tick(&mut self, now: Instant) -> bool {
        if self.snapshot.runs_normally
            && let Some(sprint) = &mut self.sprint
            && sprint.remaining > 0
        {
            sprint.started = Some(now);
            sprint.remaining -= 1;
            true
        } else {
            false
        }
    }

    pub(crate) fn finish_sprint(&mut self) -> Option<Component> {
        let sprint = self.sprint.take()?;
        self.snapshot.state.frozen = sprint.was_frozen;
        self.ticks_until_autosave = self
            .ticks_until_autosave
            .min(autosave_ticks(self.snapshot.state.rate));
        let ticks = sprint.scheduled - sprint.remaining;
        let ms = sprint.elapsed.as_nanos().max(1) as f64 / 1e6;
        let rate = (1e3 * f64::from(ticks) / ms) as i32;
        let average = if ticks == 0 {
            f64::from(self.interval.as_nanos() as f32 / 1e6)
        } else {
            ms / f64::from(ticks)
        };
        let average = (average * 100.0).round() / 100.0;
        Some(Component::translate_typed(
            "commands.tick.sprint.report",
            [rate.into(), format!("{average:.2}").into()],
        ))
    }

    pub(crate) fn record_tick(&mut self, elapsed: Duration) {
        self.times[self.samples % self.times.len()] = elapsed.as_nanos() as u64;
        self.samples = self.samples.wrapping_add(1);
    }

    pub(crate) fn end_sprint_tick(&mut self, now: Instant) {
        if let Some(sprint) = &mut self.sprint
            && let Some(start) = sprint.started.take()
        {
            sprint.elapsed += now.saturating_duration_since(start);
        }
    }

    pub(crate) fn query(&self, server_ticks: i32) -> [Component; 3] {
        let average = self.average_nanos(server_ticks);
        let status = if self.sprinting() {
            "commands.tick.status.sprinting"
        } else if self.snapshot.state.frozen {
            "commands.tick.status.frozen"
        } else if u128::from(average) > self.interval.as_nanos() {
            "commands.tick.status.lagging"
        } else {
            "commands.tick.status.running"
        };
        let rate = tenths(self.snapshot.state.rate);
        let millis = |ns: u64| tenths(ns as f32 / 1e6);
        let average = millis(average);
        let rate = if self.sprinting() {
            Component::translate(
                "commands.tick.query.rate.sprinting",
                [rate.into(), average.into()],
            )
        } else {
            Component::translate(
                "commands.tick.query.rate.running",
                [
                    rate.into(),
                    average.into(),
                    millis(self.interval.as_nanos() as u64).into(),
                ],
            )
        };
        let mut times = self.times;
        times.sort_unstable();
        [
            Component::translate(status, []),
            rate,
            Component::translate_typed(
                "commands.tick.query.percentiles",
                [
                    millis(times[50]).into(),
                    millis(times[95]).into(),
                    millis(times[99]).into(),
                    100.into(),
                ],
            ),
        ]
    }
}

fn autosave_ticks(rate: f32) -> i32 {
    ((rate * 300.0) as i32).max(100)
}

/// 命令消息的一位小数，正中间向上取整。
/// Command feedback rounds halfway values up to one decimal place.
pub(crate) fn tenths(value: f32) -> String {
    format!("{:.1}", (f64::from(value) * 10.0).round() / 10.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn autosave_keeps_an_earlier_deadline_and_uses_measured_sprint_speed() {
        let mut manager = ServerTickRateManager::default();
        manager.set_rate(1.0, 0);
        manager.set_rate(40.0, 0);
        for _ in 1..300 {
            assert!(!manager.autosave_due(0));
        }
        assert!(manager.autosave_due(0));
        assert_eq!(manager.ticks_until_autosave, 12_000);
        manager.record_tick(Duration::from_millis(10));
        manager.start_sprint(5);
        manager.reset_autosave(1);
        assert_eq!(manager.ticks_until_autosave, 29_999);
        manager.finish_sprint();
        assert_eq!(manager.ticks_until_autosave, 12_000);
    }
}
