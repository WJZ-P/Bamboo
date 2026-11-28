//! 只编进基准的独占阶段计时与计算池空队列积分。
//!
//! Benchmark-only exclusive phase timing and pool empty-queue integration.

use std::{
    cell::Cell,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(crate) enum Phase {
    Dispatch,
    Assemble,
    InstallLight,
    Spawn,
    Deliver,
    DeliverStorage,
}

const PHASES: usize = Phase::DeliverStorage as usize + 1;

#[derive(Clone, Copy, Default)]
pub struct WorldTimes([Duration; PHASES]);

impl WorldTimes {
    pub fn fields(self) -> [(&'static str, Duration); PHASES] {
        [
            ("dispatch", self.0[Phase::Dispatch as usize]),
            ("assemble_rest", self.0[Phase::Assemble as usize]),
            ("install_light", self.0[Phase::InstallLight as usize]),
            ("spawn", self.0[Phase::Spawn as usize]),
            ("deliver_rest", self.0[Phase::Deliver as usize]),
            ("deliver_storage", self.0[Phase::DeliverStorage as usize]),
        ]
    }
}

#[derive(Clone, Copy, Default)]
struct Measurement {
    totals: WorldTimes,
    active: Option<(Phase, Instant)>,
}

impl Measurement {
    fn switch(&mut self, phase: Option<Phase>, now: Instant) -> Option<Phase> {
        let previous = std::mem::replace(&mut self.active, phase.map(|p| (p, now)));
        previous.map(|(p, started)| {
            self.totals.0[p as usize] += now - started;
            p
        })
    }
}

thread_local! {
    static MEASUREMENT: Cell<Option<Measurement>> = const { Cell::new(None) };
}

pub fn start() {
    MEASUREMENT.set(Some(Measurement::default()));
}

pub fn stop() -> WorldTimes {
    let measure = MEASUREMENT.take().expect("measurement not started");
    assert!(measure.active.is_none());
    measure.totals
}

pub(crate) struct Scope {
    previous: Option<Phase>,
    enabled: bool,
}

pub(crate) fn enter(phase: Phase) -> Scope {
    let mut scope = Scope {
        previous: None,
        enabled: false,
    };
    // 用 get/set 而不是 Cell::update：后者 1.99 才稳定，超过项目 MSRV 1.96。
    // Use get/set instead of Cell::update, stabilized in 1.99, past the 1.96 MSRV.
    MEASUREMENT.with(|cell| {
        if let Some(mut m) = cell.get() {
            scope.previous = m.switch(Some(phase), Instant::now());
            scope.enabled = true;
            cell.set(Some(m));
        }
    });
    scope
}

impl Drop for Scope {
    fn drop(&mut self) {
        if self.enabled {
            MEASUREMENT.with(|cell| {
                if let Some(mut m) = cell.get() {
                    m.switch(self.previous, Instant::now());
                    cell.set(Some(m));
                }
            });
        }
    }
}

/// 在队列锁内积分：只累计队列为空且 worker 已进入 condvar 等待的时段。
///
/// Integrate under the queue lock, counting only condition-variable waiters
/// while the queue is empty.
pub(crate) struct QueueMeter {
    empty: bool,
    waiters: u32,
    last: Instant,
    total: Duration,
    /// Director 最近一次派单收尾时被写范围挡着的任务数。
    /// Tasks the write range held back at the end of the Director's latest dispatch.
    blocked: u32,
    /// 这个数是否仍然对应 Director 的现状：宿主收走回执后到下一次派单收尾之间为假。
    /// Whether that count still matches the Director: false between the host
    /// collecting replies and the end of the next dispatch.
    settled: bool,
    /// worker 已寄出的回执数，和宿主已收走的回执数。
    /// Replies sent by workers and replies the host has collected.
    sent: u64,
    collected: u64,
    blocked_totals: BlockedWait,
}

/// 空队列等活里和写范围互斥有关的三段，都是 worker×时间。
///
/// The parts of the empty-queue wait related to the write-range exclusion, in
/// worker-time.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct BlockedWait {
    /// Director 已处理完所有回执、仍有任务被写范围挡着时的空等，按
    /// `min(空闲 worker, 被挡任务)` 积分。这是互斥造成空等的下界。
    ///
    /// Idle time while the Director has handled every reply and still holds
    /// tasks back, integrated as `min(idle workers, blocked tasks)`: a lower
    /// bound on the idle time the exclusion causes.
    pub settled: Duration,
    /// 同一个积分，但不要求 Director 已处理完回执（被挡任务数可能已经过时）。
    /// 这是上界。
    ///
    /// The same integral without requiring a settled Director (the blocked
    /// count may be stale): an upper bound.
    pub stale: Duration,
    /// 有回执已寄出、宿主还没收走时的空等（等世界线程）。
    /// Idle time while a sent reply has not been collected (waiting on the world thread).
    pub unprocessed: Duration,
}

impl Default for QueueMeter {
    fn default() -> Self {
        Self {
            empty: true,
            waiters: 0,
            last: Instant::now(),
            total: Duration::ZERO,
            blocked: 0,
            settled: true,
            sent: 0,
            collected: 0,
            blocked_totals: BlockedWait::default(),
        }
    }
}

impl QueueMeter {
    fn at(&self, now: Instant) -> Duration {
        self.total
            + if self.empty {
                (now - self.last) * self.waiters
            } else {
                Duration::ZERO
            }
    }

    fn blocked_at(&self, now: Instant) -> BlockedWait {
        let mut totals = self.blocked_totals;
        if !self.empty {
            return totals;
        }
        let elapsed = now - self.last;
        let held = elapsed * self.waiters.min(self.blocked);
        totals.stale += held;
        if self.sent > self.collected {
            totals.unprocessed += elapsed * self.waiters;
        } else if self.settled {
            totals.settled += held;
        }
        totals
    }

    fn advance(&mut self, now: Instant) {
        self.blocked_totals = self.blocked_at(now);
        self.total = self.at(now);
        self.last = now;
    }

    /// worker 寄出一份回执之前调用。
    /// Called by a worker right before it sends a reply.
    pub(crate) fn reply_sent(&mut self) {
        self.advance(Instant::now());
        self.sent += 1;
    }

    /// 宿主收走了回执：`received` 是池子累计收到的回执数。Director 还没处理它们。
    /// The host collected replies: `received` is the pool's running total. The
    /// Director has not handled them yet.
    pub(crate) fn replies_collected(&mut self, received: u64) {
        self.advance(Instant::now());
        if received > self.collected {
            self.collected = received;
            self.settled = false;
        }
    }

    /// Director 派单收尾：记下此刻被写范围挡着的任务数。
    /// The Director finished dispatching: record the tasks held back now.
    pub(crate) fn set_blocked(&mut self, blocked: usize) {
        self.advance(Instant::now());
        self.blocked = u32::try_from(blocked).unwrap_or(u32::MAX);
        self.settled = true;
    }

    pub(crate) fn blocked_wait(&self) -> BlockedWait {
        self.blocked_at(Instant::now())
    }

    pub(crate) fn set_empty(&mut self, empty: bool) {
        if self.empty != empty {
            self.advance(Instant::now());
            self.empty = empty;
        }
    }

    pub(crate) fn begin_wait(&mut self) {
        self.advance(Instant::now());
        self.waiters += 1;
    }

    pub(crate) fn end_wait(&mut self) {
        self.advance(Instant::now());
        self.waiters -= 1;
    }

    pub(crate) fn empty_wait(&self) -> Duration {
        self.at(Instant::now())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_phases_are_exclusive() {
        let t0 = Instant::now();
        let at = |n| t0 + Duration::from_millis(n);
        let mut m = Measurement::default();
        assert!(m.switch(Some(Phase::Dispatch), at(0)).is_none());
        let outer = m.switch(Some(Phase::Assemble), at(2));
        m.switch(outer, at(5));
        m.switch(None, at(7));
        assert_eq!(
            m.totals.0[Phase::Dispatch as usize],
            Duration::from_millis(4)
        );
        assert_eq!(
            m.totals.0[Phase::Assemble as usize],
            Duration::from_millis(3)
        );
    }

    #[test]
    fn waiters_do_not_count_while_jobs_are_queued() {
        let t0 = Instant::now();
        let at = |n| t0 + Duration::from_millis(n);
        let mut queue = QueueMeter {
            empty: true,
            waiters: 2,
            last: t0,
            ..QueueMeter::default()
        };
        queue.advance(at(3));
        queue.empty = false;
        queue.advance(at(8));
        queue.empty = true;
        queue.waiters = 1;
        assert_eq!(queue.at(at(10)), Duration::from_millis(8));
    }

    #[test]
    fn blocked_wait_splits_settled_stale_and_unprocessed_time() {
        let t0 = Instant::now();
        let at = |n| t0 + Duration::from_millis(n);
        let ms = Duration::from_millis;
        let mut queue = QueueMeter {
            empty: true,
            waiters: 3,
            last: t0,
            blocked: 2,
            ..QueueMeter::default()
        };
        // 0–4 ms：Director 已收尾，3 个空闲 worker 里有 2 个本可以干被挡的活。
        // 0-4 ms: settled; two of the three idle workers could run blocked tasks.
        queue.advance(at(4));
        queue.sent = 1;
        // 4–6 ms：有一份回执没被收走。
        // 4-6 ms: one reply is not collected yet.
        queue.advance(at(6));
        queue.collected = 1;
        queue.settled = false;
        // 6–9 ms：回执收走了，Director 还在处理。
        // 6-9 ms: collected, the Director is still handling it.
        queue.advance(at(9));
        queue.blocked = 0;
        queue.settled = true;
        assert_eq!(
            queue.blocked_at(at(20)),
            BlockedWait {
                settled: ms(8),
                stale: ms(18),
                unprocessed: ms(6),
            }
        );
    }
}
