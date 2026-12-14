use std::time::{Duration, Instant};

pub(super) const TICK_PERIOD: Duration = Duration::from_millis(50);

#[derive(Default)]
pub(super) struct PacedTicks {
    start_late: Vec<Duration>,
    tick_wall: Vec<Duration>,
    early: usize,
    missed: usize,
    max_overrun: Duration,
}

impl PacedTicks {
    pub(super) fn record(&mut self, target: Instant, start: Instant, end: Instant) {
        self.early += usize::from(start < target);
        self.start_late
            .push(start.saturating_duration_since(target));
        self.tick_wall.push(end - start);
        let overrun = end.saturating_duration_since(target + TICK_PERIOD);
        self.missed += usize::from(!overrun.is_zero());
        self.max_overrun = self.max_overrun.max(overrun);
    }

    pub(super) fn print_fields(mut self) {
        if self.start_late.is_empty() {
            return;
        }
        let ms = |t: Duration| t.as_secs_f64() * 1000.0;
        print!(
            ",paced_early={},paced_missed={},paced_start_late_p95_ms={:.3},\
             paced_tick_wall_p95_ms={:.3},paced_tick_wall_p99_ms={:.3},paced_max_overrun_ms={:.3}",
            self.early,
            self.missed,
            ms(percentile(&mut self.start_late, 95)),
            ms(percentile(&mut self.tick_wall, 95)),
            ms(percentile(&mut self.tick_wall, 99)),
            ms(self.max_overrun),
        );
    }
}

// 最近秩百分位，调用者保证有样本。
// Nearest-rank percentile; the caller supplies at least one sample.
fn percentile(samples: &mut [Duration], rank: usize) -> Duration {
    let index = (samples.len() * rank).div_ceil(100) - 1;
    *samples.select_nth_unstable(index).1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_long_ticks_at_the_requested_rank() {
        let mut ticks = (1..=100)
            .rev()
            .map(Duration::from_millis)
            .collect::<Vec<_>>();
        assert_eq!(percentile(&mut ticks, 95), Duration::from_millis(95));
        assert_eq!(percentile(&mut ticks, 99), Duration::from_millis(99));
    }

    #[test]
    fn classifies_early_exact_and_late_ticks() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let target = at(10);
        let mut stats = PacedTicks::default();
        stats.record(target, at(9), at(20));
        stats.record(target, at(10), at(60));
        stats.record(target, at(15), at(63));
        assert_eq!(stats.early, 1);
        assert_eq!(stats.missed, 1);
        assert_eq!(stats.max_overrun, Duration::from_millis(3));
        assert_eq!(
            percentile(&mut stats.start_late, 95),
            Duration::from_millis(5)
        );
        assert_eq!(
            percentile(&mut stats.tick_wall, 95),
            Duration::from_millis(50)
        );
    }
}
