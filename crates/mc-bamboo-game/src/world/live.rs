//! 世界这一头的实况取样：派岛、收岛、一刻完了时告诉 [`Sampler`]，和卡顿诊断在同样的几处。
//!
//! The world's side of live data: tell the [`Sampler`] when islands go out, when they return and
//! when a tick is over, at the same few places as the lag watch.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use mc_bamboo_world::director::RegionId;

use super::{Master, World};
use crate::{
    island_pool::IslandPool,
    lag::Errand,
    live::{LiveFeed, Sampler},
};

impl World {
    /// 从现在起往 `feed` 里放实况。没人看时每刻只多一次原子读。
    /// Put live data into `feed` from now on. While nobody looks that is one atomic read a tick.
    pub fn feed_live(&mut self, feed: Arc<LiveFeed>) {
        self.master.live = Some(Box::new(Sampler::new(feed)));
    }

    /// 主控刚跑完一刻；空服暂停的刻也算。 / The master has just finished a tick, paused ones too.
    pub(super) fn tick_live(&mut self, now: Instant) {
        let Some(mut live) = self.master.live.take() else {
            return;
        };
        if live.tick(now, &self.master.global) {
            let threads = self.master.pool.as_ref().map_or(1, IslandPool::working);
            live.publish(
                now,
                threads,
                &self.islands,
                &self.master.global,
                self.master.lag.as_deref(),
            );
        }
        live.settle_surveys(&self.islands, self.master.paused);
        self.master.live = Some(live);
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
