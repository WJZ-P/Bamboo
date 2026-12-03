//! 按连接刻计数的入站包限速。
//! Incoming packet limits sampled on connection ticks.

use std::sync::{
    Arc, Weak,
    atomic::{AtomicI32, Ordering},
    mpsc,
};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(crate) struct Counter {
    arrivals: AtomicI32,
    exceeded: CancellationToken,
}

impl Counter {
    pub(crate) fn received(&self) {
        self.arrivals.fetch_add(1, Ordering::Relaxed);
    }

    pub(crate) async fn exceeded(counter: Option<&Arc<Self>>) {
        match counter {
            Some(counter) => counter.exceeded.cancelled().await,
            None => std::future::pending().await,
        }
    }
}

pub(crate) struct Registrations(mpsc::Sender<Weak<Counter>>);

impl Registrations {
    pub(crate) fn register(&self) -> Arc<Counter> {
        let counter = Arc::new(Counter::default());
        let _ = self.0.send(Arc::downgrade(&counter));
        counter
    }
}

pub(crate) struct Samples {
    registrations: mpsc::Receiver<Weak<Counter>>,
    groups: [Vec<(Weak<Counter>, f32)>; 20],
    index: usize,
    limit: f32,
}

impl Samples {
    pub(crate) fn new(limit: i32) -> (Registrations, Self) {
        let (tx, registrations) = mpsc::channel();
        (
            Registrations(tx),
            Self {
                registrations,
                groups: Default::default(),
                index: 0,
                limit: limit as f32,
            },
        )
    }

    pub(crate) fn tick(&mut self) {
        // 第一次连接刻就采样，每隔 20 刻再次采样；关闭的连接不占用下一轮。
        // Sample on the first connection tick and every twentieth tick thereafter.
        let group = &mut self.groups[self.index];
        group.extend(self.registrations.try_iter().map(|counter| (counter, 0.0)));
        group.retain_mut(|(counter, average)| {
            let Some(counter) = counter.upgrade() else {
                return false;
            };
            let count = counter.arrivals.swap(0, Ordering::Relaxed) as f32;
            *average = count + 0.75 * (*average - count);
            if *average > self.limit {
                tracing::warn!(
                    packets_per_second = *average,
                    "connection exceeded rate-limit"
                );
                counter.exceeded.cancel();
                return false;
            }
            true
        });
        self.index = (self.index + 1) % self.groups.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_tick_then_twenty_ticks_test_the_smoothed_rate() {
        let (registrations, mut samples) = Samples::new(4);
        let first = registrations.register();
        for _ in 0..16 {
            first.received();
        }
        samples.tick();
        assert!(!first.exceeded.is_cancelled());
        for _ in 0..5 {
            first.received();
        }
        let other = registrations.register();
        for _ in 0..17 {
            other.received();
        }
        for _ in 0..19 {
            samples.tick();
        }
        assert!(other.exceeded.is_cancelled());
        assert!(!first.exceeded.is_cancelled());
        samples.tick();
        assert!(first.exceeded.is_cancelled());
    }
}
