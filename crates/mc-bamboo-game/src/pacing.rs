//! 世界线程的节拍：睡到下一刻；睡的时候铃响了就起来做一轮刻间的请求。
//!
//! 等待逻辑不直接碰系统时钟，而是走 [`Timing`]，测试用假时钟精确推进。
//!
//! The world thread's pace: sleep until the next tick, getting up for a round
//! of between-tick requests when the bell rings. The waiting logic never
//! touches the system clock directly but goes through [`Timing`], which tests
//! replace with a fake clock they advance exactly.

use std::{
    ops::ControlFlow,
    sync::mpsc::{self, Sender},
    thread::{self, Thread},
    time::{Duration, Instant},
};

use crate::bell::Bell;

/// 离开刻只剩这么久就不再开新的一轮：剩下的请求在下一刻开头做，免得把开刻推迟。
///
/// No new round this close to the next tick: what is left runs at the start
/// of that tick instead of delaying it.
const LAST_CALL: Duration = Duration::from_micros(500);
/// 两轮之间至少隔这么久，这段时间里来的请求攒成一轮。
///
/// The least pause between two rounds; requests arriving meanwhile share one round.
const MERGE: Duration = Duration::from_millis(1);
/// 一轮之后至少歇它耗时的这么多倍，请求再密，刻间也最多占世界线程的五分之一。
///
/// Pause at least this many times a round's own duration, so however dense the
/// requests, rounds take at most a fifth of the world thread between ticks.
const REST: u32 = 4;

/// 等待时碰到的系统操作。测试钉死时间后手动推进，不依赖真实睡眠快慢。
pub(crate) trait Timing {
    fn now(&self) -> Instant;
    /// 睡 `duration`；假时钟直接把时间推进到期望醒来的时刻。
    fn sleep(&mut self, duration: Duration);
    /// 睡到 `until` 或者铃响，可能无故早醒。
    ///
    /// Sleep until `until` or until the bell rings; may wake early for no reason.
    fn wait(&mut self, until: Instant, bell: &Bell);
}

/// 生产环境用的真实单调时钟和真实睡眠。
#[derive(Default)]
pub(crate) struct WallTiming {
    alarm: Option<Alarm>,
}

impl WallTiming {
    /// Windows 上 `park_timeout` 的到点按系统时钟中断算，能差十几毫秒；`thread::sleep` 用的是
    /// 高精度定时器。所以那边另起一条小线程替世界线程 `sleep`，到点把它叫醒。别的平台上两种睡法
    /// 一样准，不起这条线程。起不来就退回 `park_timeout`。
    ///
    /// On Windows `park_timeout` expires on the system clock interrupt and can
    /// be off by more than ten milliseconds, while `thread::sleep` uses a
    /// high-resolution timer. There a small helper thread does the `sleep` for
    /// the world thread and wakes it when due. Elsewhere both are equally
    /// accurate and no thread is started. Without it (it could not start) the
    /// wait falls back to `park_timeout`.
    pub(crate) fn for_this_thread() -> Self {
        Self {
            alarm: cfg!(windows)
                .then(|| Alarm::start(thread::current()).ok())
                .flatten(),
        }
    }
}

impl Timing for WallTiming {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn sleep(&mut self, duration: Duration) {
        thread::sleep(duration);
    }

    fn wait(&mut self, until: Instant, bell: &Bell) {
        if let Some(alarm) = &mut self.alarm {
            alarm.set(until);
        }
        bell.sleep(until.saturating_duration_since(Instant::now()));
    }
}

/// 替一条线程看钟的小线程：睡到定好的时刻，把那条线程叫醒。
///
/// A small thread watching the clock for another one: it sleeps until the set
/// moment and wakes that thread.
struct Alarm {
    due: Sender<Instant>,
    last: Option<Instant>,
}

impl Alarm {
    fn start(sleeper: Thread) -> std::io::Result<Self> {
        let (due, moments) = mpsc::channel::<Instant>();
        thread::Builder::new()
            .name("bamboo-alarm".to_owned())
            .spawn(move || {
                mc_bamboo_core::thread_priority::raise_tick_thread();
                for moment in moments {
                    thread::sleep(moment.saturating_duration_since(Instant::now()));
                    sleeper.unpark();
                }
            })?;
        Ok(Self { due, last: None })
    }

    /// 定在 `moment`。同一刻里会反复等同一个时刻，只定一次。
    ///
    /// Set it for `moment`. One tick waits for the same moment repeatedly;
    /// that sets it only once.
    fn set(&mut self, moment: Instant) {
        if self.last.replace(moment) != Some(moment) {
            let _ = self.due.send(moment);
        }
    }
}

/// 世界线程独占的节拍器。
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct Pacer;

impl Pacer {
    /// 等到 `deadline`，返回时一定不早于它；已经过了就不等。等的时候铃响了就调 `serve` 做
    /// 一轮，它拿到的时刻是这一轮最晚能做到什么时候。`serve` 返回 `Break` 表示剩下的要留给
    /// 下一刻，这一次等待里不再叫它，铃也不再管。
    ///
    /// Wait until `deadline`, never returning before it; no wait once it has
    /// passed. When the bell rings meanwhile, `serve` runs a round; the moment
    /// it is given is the latest it may go on until. `Break` from `serve`
    /// leaves the rest to the next tick: it is not called again during this
    /// wait and the bell is ignored.
    pub(crate) fn wait_until<T: Timing>(
        self,
        deadline: Instant,
        timing: &mut T,
        bell: &Bell,
        mut serve: impl FnMut(&mut T, Instant) -> ControlFlow<()>,
    ) {
        let last_call = deadline.checked_sub(LAST_CALL).unwrap_or(deadline);
        let mut open = true;
        let mut earliest: Option<Instant> = None;
        loop {
            let now = timing.now();
            if now >= deadline {
                return;
            }
            if !open || now >= last_call {
                timing.sleep(deadline - now);
            } else if !bell.is_rung() {
                timing.wait(deadline, bell);
            } else if let Some(earliest) = earliest
                && now < earliest
            {
                timing.sleep(earliest.min(deadline) - now);
            } else {
                open = serve(timing, last_call).is_continue();
                let done = timing.now();
                earliest = Some(done + MERGE.max((done - now) * REST));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    /// 假时钟：睡觉按请求时长再加固定的超时量推进，记下每次睡眠；`rings` 是到了某个时刻铃会响
    /// 的安排，等铃时停在最近的一次上。
    ///
    /// A fake clock: a sleep advances by the request plus a fixed overshoot
    /// and is recorded. `rings` schedules rings; waiting on the bell stops at
    /// the next one.
    struct FakeTiming {
        now: Instant,
        start: Instant,
        oversleep: Duration,
        sleeps: Vec<Duration>,
        waits: Vec<Duration>,
        rings: Vec<Instant>,
    }

    impl FakeTiming {
        fn new(oversleep: Duration) -> Self {
            let now = Instant::now();
            Self {
                now,
                start: now,
                oversleep,
                sleeps: Vec::new(),
                waits: Vec::new(),
                rings: Vec::new(),
            }
        }

        fn ringing_at(offsets: &[Duration]) -> Self {
            let mut timing = Self::new(Duration::ZERO);
            timing.rings = offsets.iter().map(|&at| timing.start + at).collect();
            timing
        }

        /// 把已经到点的铃按响。
        fn ring_due(&mut self, bell: &Bell) {
            let now = self.now;
            self.rings.retain(|&at| {
                if at <= now {
                    bell.ring();
                }
                at > now
            });
        }
    }

    impl Timing for FakeTiming {
        fn now(&self) -> Instant {
            self.now
        }

        fn sleep(&mut self, duration: Duration) {
            self.sleeps.push(duration);
            self.now += duration + self.oversleep;
        }

        fn wait(&mut self, until: Instant, bell: &Bell) {
            let next = self.rings.iter().copied().min();
            let wake = next.map_or(until + self.oversleep, |at| at.max(self.now).min(until));
            self.waits.push(wake - self.now);
            self.now = wake;
            self.ring_due(bell);
        }
    }

    /// 等 50 ms，每一轮花 `cost`；返回每一轮开始的时刻（从头算）。
    ///
    /// Wait 50 ms with rounds costing `cost` each; return when each started.
    fn rounds(timing: &mut FakeTiming, cost: Duration, stop_after: usize) -> Vec<Duration> {
        let bell = Bell::default();
        let mut starts = Vec::new();
        Pacer.wait_until(timing.start + 50 * MS, timing, &bell, |timing, limit| {
            assert_eq!(limit, timing.start + 50 * MS - LAST_CALL);
            bell.answer();
            starts.push(timing.now - timing.start);
            timing.now += cost;
            timing.ring_due(&bell);
            if starts.len() == stop_after {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        });
        starts
    }

    #[test]
    fn a_quiet_wait_is_one_sleep() {
        let mut timing = FakeTiming::new(4 * MS);
        let deadline = timing.now + 50 * MS;
        Pacer.wait_until(deadline, &mut timing, &Bell::default(), |_, _| {
            panic!("没有铃就没有刻间的活")
        });
        assert_eq!(timing.waits, [54 * MS]);
        assert!(timing.sleeps.is_empty());
        assert_eq!(timing.now, deadline + 4 * MS);
    }

    #[test]
    fn catching_up_does_not_wait_at_all() {
        let mut timing = FakeTiming::new(MS);
        let now = timing.now;
        let bell = Bell::default();
        bell.ring();
        for deadline in [now, now - 5 * MS] {
            Pacer.wait_until(deadline, &mut timing, &bell, |_, _| {
                panic!("落后时不做刻间的活")
            });
        }
        assert!(timing.sleeps.is_empty() && timing.waits.is_empty());
        assert_eq!(timing.now, now);
    }

    #[test]
    fn a_ring_is_served_at_once_and_the_wait_goes_on() {
        let mut timing = FakeTiming::ringing_at(&[7 * MS, 30 * MS]);
        assert_eq!(rounds(&mut timing, MS / 10, 9), [7 * MS, 30 * MS]);
        assert_eq!(timing.now, timing.start + 50 * MS);
        assert_eq!(timing.waits.len(), 3, "没有铃的时候只睡，不空转");
        assert!(timing.sleeps.is_empty());
    }

    #[test]
    fn a_ring_from_during_the_tick_is_served_first_thing() {
        let mut timing = FakeTiming::ringing_at(&[Duration::ZERO]);
        assert_eq!(rounds(&mut timing, MS / 10, 9), [Duration::ZERO]);
    }

    #[test]
    fn rings_close_together_share_a_round() {
        // 5 ms 起每 0.1 ms 按一次，按 40 次。
        // Forty rings 0.1 ms apart from 5 ms on.
        let rings: Vec<Duration> = (0..40).map(|n| 5 * MS + n * MS / 10).collect();
        let mut timing = FakeTiming::ringing_at(&rings);
        let starts = rounds(&mut timing, MS / 10, 99);
        assert!((4..=6).contains(&starts.len()), "{starts:?}");
        assert!(starts.windows(2).all(|pair| pair[1] - pair[0] >= MERGE));
    }

    #[test]
    fn expensive_rounds_leave_the_thread_mostly_idle() {
        let rings: Vec<Duration> = (0..400).map(|n| n * MS / 8).collect();
        let mut timing = FakeTiming::ringing_at(&rings);
        let starts = rounds(&mut timing, 2 * MS, 99);
        assert_eq!(starts.len(), 5, "做 2 ms 歇 8 ms：{starts:?}");
    }

    #[test]
    fn no_round_starts_right_before_the_tick() {
        let mut timing = FakeTiming::ringing_at(&[50 * MS - LAST_CALL / 2]);
        assert!(rounds(&mut timing, MS, 9).is_empty());
        assert_eq!(timing.now, timing.start + 50 * MS);
    }

    #[test]
    fn a_closed_wait_ignores_the_bell() {
        let mut timing = FakeTiming::ringing_at(&[5 * MS, 10 * MS, 20 * MS]);
        assert_eq!(rounds(&mut timing, Duration::ZERO, 1), [5 * MS]);
        assert_eq!(timing.sleeps, [45 * MS], "剩下的一觉睡到开刻");
    }

    /// 第一次睡只推进请求时长的一半，之后按请求时长精确推进。
    struct EarlyTiming {
        now: Instant,
        requests: Vec<Duration>,
    }

    impl Timing for EarlyTiming {
        fn now(&self) -> Instant {
            self.now
        }

        fn sleep(&mut self, duration: Duration) {
            self.requests.push(duration);
            self.now += if self.requests.len() == 1 {
                duration / 2
            } else {
                duration
            };
        }

        fn wait(&mut self, until: Instant, _: &Bell) {
            self.sleep(until - self.now);
        }
    }

    #[test]
    fn early_wakeups_are_followed_by_another_sleep() {
        let mut timing = EarlyTiming {
            now: Instant::now(),
            requests: Vec::new(),
        };
        let deadline = timing.now + 50 * MS;
        Pacer.wait_until(deadline, &mut timing, &Bell::default(), |_, _| {
            panic!("没有铃")
        });
        assert_eq!(timing.requests.len(), 2, "提前醒后要补睡");
        assert_eq!(timing.now, deadline);
    }

    #[test]
    fn real_clock_never_returns_early() {
        let mut timing = WallTiming::for_this_thread();
        let deadline = Instant::now() + 2 * MS;
        Pacer.wait_until(deadline, &mut timing, &Bell::default(), |_, _| {
            panic!("没有铃")
        });
        assert!(Instant::now() >= deadline);
    }

    /// Windows 用的看钟线程在别的平台上也能跑：到点叫醒，同一个时刻只定一次。
    ///
    /// The clock-watching thread used on Windows works everywhere: it wakes
    /// the sleeper when due, and the same moment is set only once.
    #[test]
    fn the_alarm_wakes_the_sleeper() {
        let mut timing = WallTiming {
            alarm: Some(Alarm::start(thread::current()).unwrap()),
        };
        let bell = Bell::default();
        for _ in 0..3 {
            let deadline = Instant::now() + 5 * MS;
            while Instant::now() < deadline {
                let alarm = timing.alarm.as_mut().unwrap();
                alarm.set(deadline);
                alarm.set(deadline);
                bell.sleep(Duration::from_secs(60));
            }
            assert!(deadline.elapsed() < Duration::from_secs(30));
        }
    }
}
