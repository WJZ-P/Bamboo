//! 叫醒世界线程的铃。
//!
//! 世界线程在两刻之间睡觉，来了要及时回应的请求（挖、放、点容器、命令、聊天……，见
//! [`crate::inbound::Inbound::rings`]）时由发消息的线程按一下铃叫醒它。移动这类每刻都有、
//! 客户端不等回应的包不按铃，留到下一刻开头，或者搭别人的铃一起做。
//!
//! 消息先进队列再按铃；世界线程先清铃再抽队列。所以铃清掉以后还在队列外面的消息一定会
//! 再按一次，不会漏；代价只是偶尔多醒一次、发现没有新消息。
//!
//! The bell that wakes the world thread. It sleeps between ticks; a request
//! that wants a prompt answer (digging, placing, container clicks, commands,
//! chat, ... see [`crate::inbound::Inbound::rings`]) rings the bell from the
//! sending thread. Packets that come every tick and whose sender awaits no
//! answer, moves above all, do not ring: they wait for the next tick or ride
//! along with somebody else's ring.
//!
//! A message enters its queue before the bell rings, and the world thread
//! clears the bell before draining the queues, so a message missed by a drain
//! always rings again. The only cost is an occasional wake that finds nothing.

use std::{
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
    thread::{self, Thread},
    time::Duration,
};

/// 按过了，世界线程还没去看。
const RUNG: u8 = 1;
/// 世界线程睡着，按铃的人要叫醒它。
const ASLEEP: u8 = 2;

#[derive(Debug, Default)]
pub(crate) struct Bell {
    state: AtomicU8,
    /// 睡在铃上的线程（世界线程），第一次睡的时候登记。
    ///
    /// The thread sleeping on the bell (the world thread), set on its first sleep.
    sleeper: OnceLock<Thread>,
}

impl Bell {
    /// 按铃。世界线程醒着时只是一次原子操作；睡着时只有第一个按的人付叫醒的钱。
    ///
    /// Ring. One atomic operation while the world thread is awake; while it
    /// sleeps only the first ring pays for the wake.
    pub(crate) fn ring(&self) {
        if self.state.fetch_or(RUNG, Ordering::SeqCst) == ASLEEP
            && let Some(sleeper) = self.sleeper.get()
        {
            sleeper.unpark();
        }
    }

    pub(crate) fn is_rung(&self) -> bool {
        self.state.load(Ordering::SeqCst) & RUNG != 0
    }

    /// 清铃，返回刚才是不是按过。要在抽队列之前清。
    ///
    /// Clear the bell and return whether it had been rung. Call before draining.
    pub(crate) fn answer(&self) -> bool {
        self.state.fetch_and(!RUNG, Ordering::SeqCst) & RUNG != 0
    }

    /// 睡到铃响，最多 `limit`；铃已经按过就不睡。可能无故早醒，调用方要重新看钟。
    ///
    /// Sleep until the bell rings, for at most `limit`; return at once if it
    /// already has. May wake early for no reason, so callers look at the clock again.
    pub(crate) fn sleep(&self, limit: Duration) {
        let _ = self.sleeper.get_or_init(thread::current);
        if self.state.fetch_or(ASLEEP, Ordering::SeqCst) & RUNG == 0 {
            thread::park_timeout(limit);
        }
        self.state.fetch_and(!ASLEEP, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Instant};

    use super::*;

    #[test]
    fn a_ring_is_remembered_until_answered() {
        let bell = Bell::default();
        assert!(!bell.is_rung());
        bell.ring();
        bell.ring();
        assert!(bell.is_rung());
        assert!(bell.answer(), "两下只算一次");
        assert!(!bell.answer());
    }

    #[test]
    fn a_rung_bell_does_not_sleep() {
        let bell = Bell::default();
        bell.ring();
        let began = Instant::now();
        bell.sleep(Duration::from_secs(60));
        assert!(began.elapsed() < Duration::from_secs(30));
        assert!(bell.is_rung(), "睡醒不清铃");
    }

    /// 每一轮：对方放一件东西再按铃，这边清铃、看东西、没有就睡。漏一次叫醒就会睡满一分钟。
    ///
    /// Each round the other side stores an item and rings; this side clears,
    /// looks, and sleeps if there is nothing. One lost wake would sleep a minute.
    #[test]
    fn no_wake_is_lost_between_threads() {
        const ROUNDS: usize = 2_000;
        let bell = Arc::new(Bell::default());
        let (item, items) = std::sync::mpsc::channel();
        let (next, turn) = std::sync::mpsc::channel();
        let ringer = {
            let bell = Arc::clone(&bell);
            thread::spawn(move || {
                for round in 0..ROUNDS {
                    item.send(round).unwrap();
                    bell.ring();
                    turn.recv().unwrap();
                }
            })
        };
        let began = Instant::now();
        for expected in 0..ROUNDS {
            loop {
                bell.answer();
                if let Ok(round) = items.try_recv() {
                    assert_eq!(round, expected);
                    break;
                }
                bell.sleep(Duration::from_secs(60));
            }
            next.send(()).unwrap();
        }
        ringer.join().unwrap();
        assert!(began.elapsed() < Duration::from_secs(50), "有一次叫醒丢了");
    }
}
