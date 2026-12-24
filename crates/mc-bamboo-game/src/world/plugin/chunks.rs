//! 替插件找不在手里的区块、丢掉没人看的区块，主控的一半。另一半在 `plugin/chunks.rs`。
//! Finding chunks that were not at hand and discarding those nobody watches: the master's half of
//! `plugin/chunks.rs`.
use super::*;
use crate::{
    chunk_codec::{ChunkCodec, DimensionCodec, PackedChunk},
    director_host::plugin::{Discard, Whereabouts},
    plugin::chunks::{Copied, Packed, Read, Regenerate},
};
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_plugin::{Receipt, RetireReason};
use mc_bamboo_storage::chunk_io::StoredChunk;
use mc_bamboo_world::ticket::ChunkStatus;
use std::{
    collections::VecDeque,
    sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError},
};

/// 要丢的区块最多等这么多刻卸载干净、写完盘。 / Ticks a chunk to discard has to unload and be written.
pub(super) const SETTLING: i32 = 1200;
/// 每刻最多看这么多块。 / Chunks looked at per tick.
const LOOKS: usize = 1024;
/// 每刻最多交给 IO 线程丢这么多块，别把玩家的读写堵住。
/// Discards handed to the IO thread per tick, so players' reads and writes are not held up.
const DISCARDS: usize = 256;
/// 两刻之间替插件抄岛上的区块，每刻最多这么多（[`Copied::cost`]），约 5 ms；剩下的下一刻接着抄。
/// Copying of loaded chunks between ticks, per tick and in [`Copied::cost`]: about 5 ms. The rest
/// waits for the next tick.
const COPYING: usize = 1 << 15;
/// 关服时等 IO 线程丢完，一共最多这么久。 / Total wait for the IO thread to finish discarding on shutdown.
const LAST: std::time::Duration = std::time::Duration::from_secs(5);

struct Discarding {
    work: Regenerate,
    result: Receiver<Result<(), String>>,
}

#[derive(Default)]
pub(super) struct Chunks {
    pub(super) reads: Vec<Read>,
    /// 到哪一刻为止。 / With the tick each gives up at.
    pub(super) waiting: VecDeque<(Regenerate, i32)>,
    discarding: Vec<Discarding>,
}

impl Chunks {
    pub(super) fn is_empty(&self) -> bool {
        self.reads.is_empty() && self.waiting.is_empty() && self.discarding.is_empty()
    }
}

/// 盘上的一块。没有、读不懂、还没生成完的都是 `None`。
/// A stored chunk; `None` when missing, unreadable or only partly generated.
fn unpack(stored: Result<StoredChunk, String>, dim: DimId, pos: ChunkPos) -> Option<Packed> {
    let read = || -> Result<Option<Packed>, String> {
        let (chunk, entities) = stored?.unpack()?;
        if chunk.is_none() {
            return Ok(None);
        }
        let packed = PackedChunk {
            chunk,
            entities,
            poi: None,
        };
        let decoded = DimensionCodec(DimensionFacts::of(dim)).decode(pos, &packed)?;
        let whole = decoded.persisted_status == ChunkStatus::Full;
        Ok(whole.then(|| Packed::of_column(&decoded.column, pos)))
    };
    read().unwrap_or_else(|error| {
        warn!(?pos, %dim, %error, "a plugin asked for a stored chunk that cannot be read; the files are left as they are");
        None
    })
}

impl World {
    /// 找得到的交给后台，还在动的下一刻再看；丢得掉的丢掉。
    /// Hand what can be found to the background and look again next tick at what is moving; discard
    /// what can be discarded.
    pub(super) fn advance_plugin_chunks(&mut self) {
        let chunks = &mut self.plugin_tickets.chunks;
        if chunks.is_empty() {
            return;
        }
        let Some(session) = self.plugins.clone() else {
            return;
        };
        let disabled = |plugin: usize| session.hooks.plugins()[plugin].disabled();
        let mut copied = 0;
        for read in std::mem::take(&mut chunks.reads) {
            if !disabled(read.reading.plugin())
                && let Some(read) = self.find_chunk(read, &mut copied)
            {
                self.plugin_tickets.chunks.reads.push(read);
            }
        }

        let mut settled: Vec<(Receipt, Option<RetireReason>)> = Vec::new();
        let mut discarding = std::mem::take(&mut self.plugin_tickets.chunks.discarding);
        discarding.retain(|Discarding { work, result }| {
            let result = match result.try_recv() {
                Err(TryRecvError::Empty) => return true,
                result => result.unwrap_or_else(|gone| Err(gone.to_string())),
            };
            settled.push((work.receipt, self.discarded(work, result)));
            false
        });
        let now = self.master.global.server_ticks();
        let mut sent = 0;
        for _ in 0..self.plugin_tickets.chunks.waiting.len().min(LOOKS) {
            if sent == DISCARDS {
                break;
            }
            let Some((work, until)) = self.plugin_tickets.chunks.waiting.pop_front() else {
                break;
            };
            if disabled(work.receipt.plugin()) {
                continue;
            }
            let Some(host) = self
                .ensure_host(work.dim)
                .then(|| self.master.host.get_mut(work.dim))
                .flatten()
            else {
                settled.push((work.receipt, Some(RetireReason::Refused)));
                continue;
            };
            match host.discard_chunk(work.pos) {
                Discard::Refused => settled.push((work.receipt, Some(RetireReason::Refused))),
                Discard::Done => settled.push((work.receipt, None)),
                Discard::Sent(result) => {
                    sent += 1;
                    discarding.push(Discarding { work, result });
                }
                Discard::Later if now.wrapping_sub(until) >= 0 => {
                    settled.push((work.receipt, Some(RetireReason::TimedOut)));
                }
                Discard::Later => self.plugin_tickets.chunks.waiting.push_back((work, until)),
            }
        }
        self.plugin_tickets.chunks.discarding = discarding;
        for (receipt, failed) in settled {
            self.settle_receipt(&session, receipt, failed);
        }
    }

    fn settle_receipt(
        &mut self,
        session: &Session,
        receipt: Receipt,
        failed: Option<RetireReason>,
    ) {
        let task = receipt.schedule(Target::Global, 1);
        match failed {
            Some(reason) => self.retire_plugin_task(session, task.because(reason)),
            None => self.with_global_plugin(|ctx| session.hooks.task(task, 0, false, ctx, None)),
        }
    }

    /// 丢完了，没丢成时说为什么。 / A finished discard, with the reason when it failed.
    fn discarded(&mut self, work: &Regenerate, result: Result<(), String>) -> Option<RetireReason> {
        match result {
            Ok(()) => {
                if let Some(host) = self.master.host.get_mut(work.dim) {
                    host.forget_discarded(work.pos);
                }
                None
            }
            Err(error) => {
                warn!(pos = ?work.pos, dim = %work.dim, %error, "could not discard a chunk for a plugin; it is unchanged");
                Some(RetireReason::Refused)
            }
        }
    }

    /// 还在进出岛、它的岛还在跑、或者这一刻抄够了时原样还回来。
    /// Gives the read back while the chunk is moving, its island is running, or enough was copied
    /// this tick.
    fn find_chunk(&mut self, read: Read, spent: &mut usize) -> Option<Read> {
        let Read {
            dim, pos, flags, ..
        } = read;
        if let Some(home) = self.islands.island_of_chunk_in(dim, pos) {
            if *spent >= COPYING {
                return Some(read);
            }
            let region = &self.islands.get(home).expect("刚查过的岛").region;
            let copied = Copied::from_region(region, pos).expect("刚查过加载着");
            *spent += copied.cost();
            read.reading
                .hand_over(|reading| reading.answer(Some(copied.pack())));
            return None;
        }
        let host = self
            .ensure_host(dim)
            .then(|| self.master.host.get_mut(dim))
            .flatten();
        let Some(host) = host else {
            read.reading.hand_over(|reading| reading.answer(None));
            return None;
        };
        match host.whereabouts(pos) {
            Whereabouts::Moving => return Some(read),
            // 没生成完的不算有。 / One that is not fully generated does not count.
            Whereabouts::Parked(column)
                if column.chunk_column().chunk().archive().status == ChunkStatus::Full =>
            {
                let copied = Copied::from_column(column, pos);
                read.reading
                    .hand_over(|reading| reading.answer(Some(copied.pack())));
                return None;
            }
            Whereabouts::Parked(_) | Whereabouts::Away => {}
        }
        let whole = (flags & abi::READ_GENERATE != 0).then(|| host.whole_chunk());
        let made = move || whole.map(|whole| Packed::of_column(&whole.generate(pos), pos));
        if flags == 0 {
            read.reading.hand_over(|reading| reading.answer(None));
            return None;
        }
        let reading = read.reading;
        let world = mc_bamboo_data::world_data::carry();
        let ask = move |stored: Result<StoredChunk, String>| {
            let _bound = world.bind();
            reading.hand_over(move |reading| {
                reading.answer(unpack(stored, dim, pos).or_else(made));
            });
        };
        if let Some(ask) = host.copy_stored(pos, ask) {
            ask(Ok(StoredChunk::default()));
        }
        None
    }

    /// 关服：正在丢的等它丢完，还没动手的都不丢了。读的不再回调。
    /// Shutting down: wait for discards under way and drop the ones not started. Reads get no
    /// callback any more.
    pub(super) fn stop_plugin_chunks(&mut self, session: &Session) -> Vec<Scheduled> {
        let chunks = std::mem::take(&mut self.plugin_tickets.chunks);
        let until = std::time::Instant::now() + LAST;
        let mut left = Vec::new();
        for Discarding { work, result } in chunks.discarding {
            let wait = until.saturating_duration_since(std::time::Instant::now());
            match result.recv_timeout(wait) {
                Err(RecvTimeoutError::Timeout) => left.push(work.receipt),
                result => {
                    let result = result.unwrap_or_else(|gone| Err(gone.to_string()));
                    let failed = self.discarded(&work, result);
                    self.settle_receipt(session, work.receipt, failed);
                }
            }
        }
        let waiting = chunks.waiting.into_iter().map(|(work, _)| work.receipt);
        left.extend(waiting);
        let stop = |receipt: Receipt| receipt.schedule(Target::Global, 1);
        left.into_iter().map(stop).collect()
    }
}
