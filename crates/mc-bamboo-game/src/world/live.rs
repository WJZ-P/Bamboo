//! 世界这一头的实况取样：派岛、收岛、一刻完了时告诉 [`Sampler`]，和卡顿诊断在同样的几处。
//!
//! The world's side of live data: tell the [`Sampler`] when islands go out, when they return and
//! when a tick is over, at the same few places as the lag watch.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_world::director::{Owner, RegionId, owner_is_held};

use super::{Master, World};
use crate::{
    island::dim_of,
    island_pool::{HandBack, IslandPool},
    lag::Errand,
    live::{LiveFeed, Sampler, View},
};

/// 等岛等了这么久，就不等这一刻跑完再取样。平常慢一点的刻不算，那时等跑完再取的更全。
/// After waiting this long for islands, sample without waiting for the end of the tick. A tick
/// that is merely slow is not worth it, as a sample after it says more.
const LONG_WAIT: Duration = Duration::from_secs(1);

impl World {
    /// 从现在起往 `feed` 里放实况。没人看时每刻只多一次原子读。
    /// Put live data into `feed` from now on. While nobody looks that is one atomic read a tick.
    pub fn feed_live(&mut self, feed: Arc<LiveFeed>) {
        self.master.live = Some(Box::new(Sampler::new(feed)));
    }

    /// 主控刚跑完一刻；空服暂停的刻也算。 / The master has just finished a tick, paused ones too.
    pub(super) fn tick_live(&mut self, now: Instant) {
        self.sample_live(now, None);
    }

    /// 不分岛时主控一直等着岛，岛卡住就没有下一刻：等久了就趁等的时候取样。`returned` 是已经
    /// 跑完、还没放回表里的岛。
    ///
    /// With the world in one piece the master waits for its islands, and while one is stuck there
    /// is no next tick: after a long wait, samples are taken during it. `returned` are the islands
    /// that are done and not back in the table yet.
    pub(super) fn wait_live(&mut self, dispatched: Instant, returned: &[Box<HandBack>]) {
        let now = Instant::now();
        if now.saturating_duration_since(dispatched) >= LONG_WAIT {
            self.sample_live(now, Some(returned));
        }
    }

    fn sample_live(&mut self, now: Instant, waiting: Option<&[Box<HandBack>]>) {
        let Some(mut live) = self.master.live.take() else {
            return;
        };
        if live.tick(now, &self.master.global) {
            let returned = waiting.unwrap_or_default();
            let shapeless = live.shapeless(&self.islands, returned);
            if !shapeless.is_empty() {
                // 等岛的时候宿主借给了 Director 线程，看一眼再还给它。
                // While waiting, the Director's thread has the host: take it back for a look.
                if waiting.is_some() {
                    self.recall_director();
                }
                for (id, chunks) in self.chunks_away(&shapeless) {
                    let away = self.islands.away(id).expect("刚问过，还在外面");
                    live.fill_in(id, away.dispatched, chunks);
                }
                if waiting.is_some() {
                    self.lend_director();
                }
            }
            let view = View {
                threads: self.master.pool.as_ref().map_or(1, IslandPool::working),
                islands: &self.islands,
                returned,
                global: &self.master.global,
                lag: self.master.lag.as_deref(),
                centers: &self.master.ticket_centers,
            };
            live.publish(now, &view);
        }
        live.settle_surveys(&self.islands, self.master.paused);
        self.master.live = Some(live);
    }

    /// 在外面跑的这几个岛各拿着哪些区块，照 Director 记的。要过一遍全部区块，所以一起问。
    /// The chunks that these islands, all of them out, hold by the Director's records. It goes
    /// through every chunk, so ask for all of them at once.
    fn chunks_away(&self, ids: &[RegionId]) -> BTreeMap<RegionId, Vec<ChunkPos>> {
        let mut held = BTreeMap::new();
        let dims: BTreeSet<DimId> = ids.iter().map(|&id| dim_of(id)).collect();
        for dim in dims {
            let Some(host) = self.master.host.get(dim) else {
                continue;
            };
            let director = host.director();
            let mut here: BTreeMap<RegionId, BTreeSet<ChunkPos>> = BTreeMap::new();
            for &id in ids.iter().filter(|&&id| dim_of(id) == dim) {
                // 正在交过去、收回来的，记录里没有写是哪个岛。
                // The records do not say which island one on its way there or back belongs to.
                let away = self.islands.away(id);
                let mut moving: BTreeSet<ChunkPos> = away
                    .iter()
                    .flat_map(|away| &away.unacked)
                    .copied()
                    .collect();
                moving.extend(host.posted_reclaims(id));
                moving.retain(|&pos| director.owner_at(pos).is_some_and(owner_is_held));
                here.insert(id, moving);
            }
            for record in director.owners() {
                if let Owner::Region(id) = record.owner
                    && let Some(chunks) = here.get_mut(&id)
                {
                    chunks.insert(record.pos);
                }
            }
            let here = here.into_iter();
            held.extend(here.map(|(id, chunks)| (id, chunks.into_iter().collect())));
        }
        held
    }

    /// 齐步时岛就在这条线程上跑，便签在它们这一刻的前后各办一半。
    /// In lockstep the islands tick on this thread; their notes are handled in two halves, before
    /// and after.
    pub(super) fn begin_inline_errands(&mut self) {
        if let Some(live) = self.master.live.as_mut().filter(|live| !live.idle()) {
            for island in self.islands.iter_mut() {
                island.errand = live.errand(island.id, None);
                if let Some(errand) = &mut island.errand {
                    errand.begin(&mut island.region);
                }
            }
        }
    }

    pub(super) fn finish_inline_errands(&mut self) {
        if let Some(live) = self.master.live.as_mut().filter(|live| !live.idle()) {
            for island in self.islands.iter_mut() {
                let mut errand = island.errand.take();
                if let Some(errand) = &mut errand {
                    errand.finish(&mut island.region);
                }
                live.island_ran(
                    island.id,
                    Duration::ZERO,
                    island.region.profiler.times_this_tick().island(),
                    Instant::now(),
                    errand.as_deref_mut(),
                );
            }
        }
    }
}

impl Master {
    /// 这个岛这一趟带着上路的便签：卡顿诊断和看实况的各写各的。
    /// The note this island takes along, written on by the lag watch and for live data.
    pub(super) fn errand(&mut self, id: RegionId) -> Option<Box<Errand>> {
        let errand = self.lag.as_mut().and_then(|lag| lag.errand(id));
        match &mut self.live {
            Some(live) => live.errand(id, errand),
            None => errand,
        }
    }
}

#[cfg(test)]
#[path = "live_bench.rs"]
mod bench;
#[cfg(test)]
#[path = "live_tests.rs"]
mod tests;
