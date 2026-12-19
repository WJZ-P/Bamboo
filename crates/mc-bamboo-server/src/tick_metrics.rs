//! Low-cost, opt-in measurements of the *master* clock, not island throughput.
//! The world thread owns the accumulator. The reader never holds a lock across
//! serialization, and a slow reader can at most skip a publication.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use mc_bamboo_game::MasterTick;
use serde::Serialize;

const WINDOW: Duration = Duration::from_secs(1);
const STALE: Duration = Duration::from_millis(2500);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TickPhase {
    Running,
    EmptyPaused,
    Frozen,
    Sprinting,
}

/// Health of the current generation. A missing `window` means there is not
/// yet a full second in the current phase/rate, or the world isn't ticking.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TickMetrics {
    pub phase: TickPhase,
    pub target_tps: f32,
    pub window: Option<TickWindow>,
    /// No publication for several sampling intervals. Don't show old rates as current.
    pub stale: bool,
}

/// Elapsed time includes pacing. Tick work excludes it, but includes master
/// waits for island results and the connection hook, not just CPU time.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TickWindow {
    pub ticks: u64,
    pub tps: f64,
    pub mean_mspt: f64,
    pub peak_mspt: f64,
}

#[derive(Default)]
pub(crate) struct Latest(Mutex<Option<(Instant, TickMetrics)>>);

impl Latest {
    pub(crate) fn snapshot(&self) -> Option<TickMetrics> {
        self.at(Instant::now())
    }

    fn at(&self, now: Instant) -> Option<TickMetrics> {
        let (last, mut metrics) = (*self.0.lock().ok()?)?;
        if now.saturating_duration_since(last) > STALE {
            metrics.stale = true;
            metrics.window = None;
        }
        Some(metrics)
    }
}

#[derive(Default)]
struct Totals {
    count: u64,
    work: Duration,
    peak: Duration,
}

pub(crate) struct Reporter {
    latest: Arc<Latest>,
    state: Option<(TickPhase, f32)>,
    since: Option<Instant>,
    totals: Totals,
}

impl Reporter {
    pub(crate) fn new(latest: Arc<Latest>) -> Self {
        Self {
            latest,
            state: None,
            since: None,
            totals: Totals::default(),
        }
    }

    fn publish(&self, tick: MasterTick, phase: TickPhase, window: Option<TickWindow>) -> bool {
        if let Ok(mut latest) = self.latest.0.try_lock() {
            *latest = Some((
                tick.finished,
                TickMetrics {
                    phase,
                    target_tps: tick.target_rate,
                    window,
                    stale: false,
                },
            ));
            true
        } else {
            false
        }
    }

    pub(crate) fn record(&mut self, tick: MasterTick) {
        let phase = if tick.paused {
            TickPhase::EmptyPaused
        } else if tick.sprinting {
            TickPhase::Sprinting
        } else if tick.frozen {
            TickPhase::Frozen
        } else {
            TickPhase::Running
        };
        let state = (phase, tick.target_rate);
        // Boundaries are completed ticks. Exclude the partial first interval,
        // and don't mix pause, sprint or /tick rate changes into the next window.
        if self.state != Some(state) {
            if self.publish(tick, phase, None) {
                self.state = Some(state);
                self.since = Some(tick.finished);
                self.totals = Totals::default();
            }
            return;
        }
        let elapsed = tick
            .finished
            .saturating_duration_since(self.since.expect("published phase"));
        let work = tick.finished.saturating_duration_since(tick.started);
        self.totals.count += 1;
        self.totals.work += work;
        self.totals.peak = self.totals.peak.max(work);
        if elapsed < WINDOW {
            return;
        }
        let n = self.totals.count as f64;
        let window =
            matches!(phase, TickPhase::Running | TickPhase::Sprinting).then(|| TickWindow {
                ticks: self.totals.count,
                tps: n / elapsed.as_secs_f64(),
                mean_mspt: self.totals.work.as_secs_f64() * 1000.0 / n,
                peak_mspt: self.totals.peak.as_secs_f64() * 1000.0,
            });
        if self.publish(tick, phase, window) {
            self.since = Some(tick.finished);
            self.totals = Totals::default();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(start: Instant, end_ms: u64, busy_ms: u64) -> MasterTick {
        MasterTick {
            started: start + Duration::from_millis(end_ms - busy_ms),
            finished: start + Duration::from_millis(end_ms),
            target_rate: 20.0,
            paused: false,
            frozen: false,
            sprinting: false,
        }
    }

    #[test]
    fn time_between_completions_is_distinct_from_work_and_peak() {
        let now = Instant::now();
        let mut r = Reporter::new(Arc::default());
        assert!(r.latest.at(now).is_none());
        r.record(sample(now, 50, 10));
        for n in 2..=21 {
            r.record(sample(now, n * 50, if n == 21 { 25 } else { 5 }));
        }
        let report = r.latest.at(now + Duration::from_millis(1050)).unwrap();
        let window = report.window.unwrap();
        assert_eq!(window.ticks, 20);
        assert_eq!(window.tps, 20.0);
        assert_eq!(window.mean_mspt, 6.0);
        assert_eq!(window.peak_mspt, 25.0);
        let stale = r.latest.at(now + Duration::from_secs(4)).unwrap();
        assert!(stale.stale && stale.window.is_none());
    }

    #[test]
    fn paused_frozen_and_rate_changes_never_reuse_a_previous_window() {
        let now = Instant::now();
        let mut r = Reporter::new(Arc::default());
        r.record(sample(now, 0, 0));
        r.record(sample(now, 1250, 1250));
        let window = r.latest.at(now).unwrap().window.unwrap();
        assert_eq!(window.tps, 0.8);
        assert_eq!(window.mean_mspt, 1250.0);
        for (i, phase) in [
            TickPhase::EmptyPaused,
            TickPhase::Frozen,
            TickPhase::Sprinting,
            TickPhase::Running,
        ]
        .into_iter()
        .enumerate()
        {
            let tick = MasterTick {
                paused: phase == TickPhase::EmptyPaused,
                frozen: phase == TickPhase::Frozen,
                sprinting: phase == TickPhase::Sprinting,
                ..sample(now, 1500 + i as u64 * 50, 1)
            };
            r.record(tick);
            let snapshot = r.latest.at(tick.finished).unwrap();
            assert_eq!(snapshot.phase, phase);
            assert!(snapshot.window.is_none());
        }
        let tick = MasterTick {
            target_rate: 10.0,
            ..sample(now, 2800, 5)
        };
        r.record(tick);
        let snapshot = r.latest.at(tick.finished).unwrap();
        assert_eq!(snapshot.target_tps, 10.0);
        assert!(snapshot.window.is_none());
    }

    #[test]
    fn reader_contention_does_not_block_the_master_or_drop_tick_work() {
        let now = Instant::now();
        let latest = Arc::new(Latest::default());
        let mut r = Reporter::new(latest.clone());
        r.record(sample(now, 0, 0));
        let reading = latest.0.lock().unwrap();
        r.record(sample(now, 1000, 125));
        drop(reading);
        r.record(sample(now, 1200, 25));
        let window = latest
            .at(now + Duration::from_millis(1200))
            .unwrap()
            .window
            .unwrap();
        assert_eq!(window.ticks, 2);
        assert_eq!(window.mean_mspt, 75.0);
    }
}
