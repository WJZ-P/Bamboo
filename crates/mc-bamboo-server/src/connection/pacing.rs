//! 区块发多快：按这条连接实际送到的速度算。
//!
//! 原版客户端收完一批就回一个「每刻想要几个」，算法是每刻只拿 7 ms 收区块
//! （`ChunkBatchSizeCalculator`），也就是最多用上链路的七分之一，而且每次确认只慢慢变。
//! 照它发，10 Mbps 的玩家铺满视距要十几秒，其实两三秒就能传完。服务端自己知道每一批什么
//! 时候写出去、什么时候被确认，所以在确认转给世界线程之前，把里面的数换成按实测算的：
//! 用掉链路的一大半，留一段空给别的包。世界线程照旧按这个数发。
//!
//! How fast to send chunks, from what this connection actually delivers. The vanilla client
//! acknowledges a batch with the chunks per tick it wants, computed to spend 7 ms of every
//! tick receiving (`ChunkBatchSizeCalculator`): a seventh of the link at best, and adjusting
//! only slowly. The server knows when each batch was written and when it was acknowledged, so
//! before the acknowledgement reaches the world thread its number is replaced by a measured
//! one that uses most of the link and leaves the rest to other packets.

use std::{
    collections::VecDeque,
    sync::{Mutex, PoisonError},
    time::Duration,
};

use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_game::Segment;
use mc_bamboo_protocol::{codec::decode_varint, frame::find_packet_frame};
use tokio::time::Instant;

/// 一刻的长度。
const TICK: f64 = 0.05;
/// 一刻里拿来传区块的比例。剩下的留给别的包，它们最多晚这么一小段。
const LINK_SHARE: f64 = 0.75;
/// 客户端自己的算法用掉一刻里的 7 ms；把它报的数乘上这个倍数就是整条链路。
const CLIENT_FULL_LINK: f32 = 50.0 / 7.0;
/// 一个区块至少算这么久：再快也受两头编解码限制，也免得除以零。
const FASTEST_CHUNK: f64 = 50e-6;
/// 每来一批，之前量到的只算一半。
const MEMORY: f64 = 0.5;
/// 第一次确认之前当作每刻这么多，之后才有实测。
const FIRST_ALLOWANCE: f32 = 25.0;
/// 往返时延取最近这么久里的最小值。
const ROUND_TRIP_WINDOW: Duration = Duration::from_secs(10);

/// 写出去、还没确认的一批。
#[derive(Debug, Clone, Copy)]
struct Sent {
    at: Instant,
    chunks: usize,
}

/// 两段窗口里各自的最小往返，合起来就是最近 10–20 秒的最小值。
#[derive(Debug, Default)]
struct RoundTrip {
    current: Option<Duration>,
    previous: Option<Duration>,
    turned: Option<Instant>,
}

impl RoundTrip {
    fn observe(&mut self, now: Instant, sample: Duration) -> Duration {
        let turned = *self.turned.get_or_insert(now);
        if now.saturating_duration_since(turned) >= ROUND_TRIP_WINDOW {
            self.previous = self.current.take();
            self.turned = Some(now);
        }
        let current = self.current.map_or(sample, |known| known.min(sample));
        self.current = Some(current);
        self.previous.map_or(current, |known| known.min(current))
    }
}

#[derive(Debug)]
struct State {
    in_flight: VecDeque<Sent>,
    round_trip: RoundTrip,
    acknowledged: Option<Instant>,
    /// 最近几批占用链路的秒数和送到的区块数，越近越重。
    busy: f64,
    delivered: f64,
    allowance: f32,
}

/// 写的一头记下每批什么时候开始写，读的一头在确认到来时算出接下来发多快。两头在同一个
/// 任务里，锁不会有人抢。
#[derive(Debug)]
pub(super) struct ChunkPacer(Mutex<State>);

impl ChunkPacer {
    /// `round_trip` 是登录时量到的往返；没量到就等第一批确认。
    pub(super) fn new(round_trip: Option<Duration>) -> Self {
        Self(Mutex::new(State {
            in_flight: VecDeque::new(),
            round_trip: RoundTrip {
                current: round_trip,
                ..RoundTrip::default()
            },
            acknowledged: None,
            busy: 0.0,
            delivered: 0.0,
            allowance: FIRST_ALLOWANCE,
        }))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 一批帧开始写了；里面有区块就记下来。世界线程一刻最多放一批区块，都在同一批帧里。
    pub(super) fn sending(&self, now: Instant, segments: &[Segment]) {
        let chunks = segments
            .iter()
            .filter(|segment| matches!(segment, Segment::Shared(frames) if is_chunk(frames.raw())))
            .count();
        if chunks > 0 {
            self.state().in_flight.push_back(Sent { at: now, chunks });
        }
    }

    /// 客户端确认了一批，`desired` 是它报的数。返回交给世界线程的「每刻几个」。
    pub(super) fn acknowledged(&self, now: Instant, desired: f32) -> f32 {
        let mut state = self.state();
        let Some(sent) = state.in_flight.pop_front() else {
            return desired;
        };
        if desired.is_nan() {
            return desired;
        }
        let latency = now.saturating_duration_since(sent.at);
        let round_trip = state.round_trip.observe(now, latency);
        // 这一批独占链路的时间：从能到达的最早时刻、或者上一批收完的时刻算起。
        // The time this batch had the link: from the earliest it could arrive or from when
        // the batch before it was done.
        let began = match state.acknowledged {
            Some(previous) => previous.max(sent.at + round_trip),
            None => sent.at + round_trip,
        };
        let busy = now
            .saturating_duration_since(began)
            .as_secs_f64()
            .max(sent.chunks as f64 * FASTEST_CHUNK);
        state.acknowledged = Some(now);
        state.busy = state.busy * MEMORY + busy;
        state.delivered = state.delivered * MEMORY + sent.chunks as f64;
        let measured = (LINK_SHARE * TICK * state.delivered / state.busy) as f32;
        // 一次最多翻倍；不超过客户端自己量到的整条链路，也不低于它要的。
        // At most doubling at once, never above the whole link as the client measures it and
        // never below what it asks for.
        let allowance = measured
            .min(state.allowance * 2.0)
            .min(desired * CLIENT_FULL_LINK)
            .max(desired);
        state.allowance = allowance.clamp(1.0, 64.0);
        allowance
    }
}

fn is_chunk(frame: &[u8]) -> bool {
    let Ok(Some(bounds)) = find_packet_frame(frame) else {
        return false;
    };
    decode_varint(&frame[bounds.header_len..])
        .is_ok_and(|(id, _)| id == clientbound::LEVEL_CHUNK_WITH_LIGHT)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mc_bamboo_game::SharedFrames;

    use super::*;

    const CHUNK: usize = 25;

    /// 一批 `count` 个区块的帧，前后夹着普通帧和共享的别的包。
    fn batch(count: usize) -> Vec<Segment> {
        let frame = |id: i32| {
            let mut body = Vec::new();
            mc_bamboo_protocol::codec::write_varint(&mut body, id);
            body.push(0);
            let mut out = Vec::new();
            mc_bamboo_protocol::codec::write_varint(&mut out, body.len() as i32);
            out.extend(body);
            out
        };
        let shared = |id| Segment::Shared(Arc::new(SharedFrames::new(frame(id))));
        let mut segments = vec![
            Segment::Raw(frame(clientbound::CHUNK_BATCH_START)),
            shared(clientbound::CHUNK_BATCH_START),
        ];
        segments.extend((0..count).map(|_| shared(clientbound::LEVEL_CHUNK_WITH_LIGHT)));
        segments
    }

    fn millis(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    /// 一批 `CHUNK` 个，独占链路 `busy` 毫秒，往返 `round_trip` 毫秒，收到确认才发下一批；
    /// 返回最后算出的数。
    fn settle(pacer: &ChunkPacer, round_trip: u64, busy: u64, desired: f32) -> f32 {
        let mut now = Instant::now();
        let mut allowance = 0.0;
        for _ in 0..8 {
            pacer.sending(now, &batch(CHUNK));
            now += millis(round_trip + busy);
            allowance = pacer.acknowledged(now, desired);
        }
        allowance
    }

    #[test]
    fn the_pace_uses_most_of_the_link_whatever_the_round_trip() {
        // 25 个占 50 ms：整条链路每刻 25 个，拿来用的是其中四分之三。
        // 25 in 50 ms: the whole link carries 25 per tick, three quarters of it are used.
        for round_trip in [1, 40, 200] {
            let pacer = ChunkPacer::new(Some(millis(round_trip)));
            let allowance = settle(&pacer, round_trip, 50, 3.5);
            assert!(
                (18.0..=19.5).contains(&allowance),
                "{round_trip} ms: {allowance}"
            );
        }
    }

    #[test]
    fn the_client_bounds_the_pace_from_both_sides() {
        let pacer = ChunkPacer::new(Some(millis(10)));
        // 客户端自己量到每刻最多收得下 14 个左右。
        // The client itself measured that it takes in about 14 per tick at most.
        let allowance = settle(&pacer, 10, 1, 2.0);
        assert!(
            (allowance - 2.0 * CLIENT_FULL_LINK).abs() < 0.01,
            "{allowance}"
        );
        // 要得比量到的多就照它要的给。
        // Asking for more than measured is granted.
        assert_eq!(settle(&pacer, 10, 500, 64.0), 64.0);
    }

    #[test]
    fn overlapping_batches_count_the_link_once() {
        // 每 50 ms 发一批，每批占 50 ms，往返 200 ms：几批同时在路上。
        // A batch every 50 ms, each taking 50 ms, over a 200 ms round trip: several in flight.
        let pacer = ChunkPacer::new(Some(millis(200)));
        let mut now = Instant::now();
        let mut allowance = 0.0;
        for step in 0..20 {
            pacer.sending(now, &batch(CHUNK));
            now += millis(50);
            if step >= 4 {
                allowance = pacer.acknowledged(now, 3.5);
            }
        }
        assert!((18.0..=19.5).contains(&allowance), "{allowance}");
    }

    #[test]
    fn batches_without_chunks_and_unexpected_acknowledgements_pass_through() {
        let pacer = ChunkPacer::new(None);
        let now = Instant::now();
        pacer.sending(now, &batch(0));
        assert_eq!(pacer.acknowledged(now, 5.0), 5.0);
        pacer.sending(now, &batch(3));
        assert!(pacer.acknowledged(now, f32::NAN).is_nan());
        assert!(pacer.state().in_flight.is_empty());
    }

    #[test]
    fn the_round_trip_forgets_old_minimums() {
        let mut known = RoundTrip::default();
        let start = Instant::now();
        assert_eq!(known.observe(start, millis(20)), millis(20));
        assert_eq!(known.observe(start + millis(9_000), millis(90)), millis(20));
        assert_eq!(
            known.observe(start + millis(11_000), millis(80)),
            millis(20)
        );
        assert_eq!(
            known.observe(start + millis(22_000), millis(85)),
            millis(80)
        );
    }
}
