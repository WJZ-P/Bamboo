//! 包新增的时钟和岛读的快照。内置的两个时钟仍直接放在主控和岛上。
//! Pack clocks and island snapshots. The two built-in clocks stay inline on both sides.

use std::sync::Arc;

use mc_bamboo_data::{
    keyed::WORLD_CLOCK, registries::world_clock, timeline::ClockSnapshot, world_data::Bound,
};

use super::{Clock, Global, GlobalView};
use crate::datapack::DataGeneration;

const OVERWORLD: &str = "minecraft:overworld";
const END: &str = "minecraft:the_end";

/// 只为新增时钟分配。岛交回快照后复用那一页，避免每刻复制时分配。
/// Allocate only for added clocks. Reuse pages released by islands between ticks.
pub(super) struct PackClocks {
    current: Arc<[Clock]>,
    spare: Vec<Arc<[Clock]>>,
}

impl PackClocks {
    fn new(count: usize) -> Self {
        let page = || Arc::from(vec![Clock::default(); count]);
        Self {
            current: page(),
            spare: vec![page(), page()],
        }
    }

    pub(super) fn snapshot(&self) -> Arc<[Clock]> {
        Arc::clone(&self.current)
    }

    pub(super) fn writable(&mut self) -> &mut [Clock] {
        if Arc::strong_count(&self.current) != 1 {
            if let Some(page) = self
                .spare
                .iter_mut()
                .find(|page| Arc::strong_count(page) == 1)
            {
                Arc::make_mut(page).copy_from_slice(&self.current);
                std::mem::swap(page, &mut self.current);
            } else {
                self.spare.push(self.snapshot());
            }
        }
        Arc::make_mut(&mut self.current)
    }
}

fn keys(data: &DataGeneration) -> Option<&[String]> {
    data.bound.registries.as_ref()?.keys(WORLD_CLOCK)
}

fn extra_index(data: &DataGeneration, name: &str) -> Option<usize> {
    keys(data)?
        .iter()
        .filter(|key| !matches!(key.as_str(), OVERWORLD | END))
        .position(|key| key == name)
}

fn all<'a>(
    data: &'a DataGeneration,
    overworld: Clock,
    end: Clock,
    extra: &'a [Clock],
) -> impl Iterator<Item = (&'a str, Clock)> {
    let names = keys(data);
    let core = if names.is_none() {
        world_clock::NAMES
    } else {
        &[]
    };
    let mut extra = extra.iter();
    core.iter()
        .copied()
        .chain(names.into_iter().flatten().map(String::as_str))
        .map(move |key| {
            (
                key,
                match key {
                    OVERWORLD => overworld,
                    END => end,
                    _ => extra.next().copied().unwrap_or_default(),
                },
            )
        })
}

impl Global {
    /// 时钟先按注册表建齐，再按名字套用存档。
    /// Instantiate all clocks before applying saved states by name.
    pub(crate) fn init_clocks(&mut self) {
        self.pack_clocks = keys(&self.packs.data)
            .map(|keys| keys.len().saturating_sub(world_clock::NAMES.len()))
            .filter(|&count| count > 0)
            .map(|count| Box::new(PackClocks::new(count)));
    }

    pub(crate) fn clock_id(&self, name: &str) -> Option<i32> {
        match keys(&self.packs.data) {
            Some(keys) => keys.iter().position(|key| key == name).map(|id| id as i32),
            None => world_clock::by_name(name),
        }
    }

    pub(crate) fn clock_named(&self, name: &str) -> Option<&Clock> {
        match name {
            OVERWORLD => Some(&self.clock),
            END => Some(&self.end_clock),
            _ => self
                .pack_clocks
                .as_ref()?
                .current
                .get(extra_index(&self.packs.data, name)?),
        }
    }

    pub(crate) fn clock_named_mut(&mut self, name: &str) -> Option<&mut Clock> {
        match name {
            OVERWORLD => Some(&mut self.clock),
            END => Some(&mut self.end_clock),
            _ => {
                let index = extra_index(&self.packs.data, name)?;
                self.pack_clocks.as_mut()?.writable().get_mut(index)
            }
        }
    }

    /// 注册表顺序就是整表同步的编号顺序。
    /// Registry order is wire id order for full synchronization.
    pub(crate) fn registered_clocks(&self) -> impl Iterator<Item = (&str, Clock)> {
        all(
            &self.packs.data,
            self.clock,
            self.end_clock,
            self.pack_clocks.as_ref().map_or(&[], |pool| &pool.current),
        )
    }

    fn clock_snapshot(&self) -> ClockSnapshot {
        ClockSnapshot {
            end: self.end_clock.total_ticks,
            extra: self.pack_clocks.as_deref().map(PackClocks::snapshot),
        }
    }

    pub(super) fn bind_clocks(&self) -> Bound {
        self.packs.data.bind().with_clocks(self.clock_snapshot())
    }

    pub(crate) fn bind_data(&self) -> Option<Bound> {
        let bound = self.packs.data.bound.ensure()?;
        Some(if self.packs.data.bound.registries_have_timelines() {
            bound.with_clocks(self.clock_snapshot())
        } else {
            bound
        })
    }

    pub(crate) fn publish_clock_ticks(&self) {
        let data = &self.packs.data.bound;
        if data.registries_have_timelines() {
            data.refresh_clocks(self.clock_snapshot());
        }
    }
}

impl GlobalView {
    pub(crate) fn bind_data(&self) -> Bound {
        let bound = self.data.bind();
        if self.data.bound.registries_have_timelines() {
            bound.with_clocks(ClockSnapshot {
                end: self.end_clock.total_ticks,
                extra: self.pack_clocks.clone(),
            })
        } else {
            bound
        }
    }

    pub(crate) fn clocks(&self) -> impl Iterator<Item = (&str, Clock)> {
        all(
            &self.data,
            self.clock,
            self.end_clock,
            self.pack_clocks.as_deref().unwrap_or_default(),
        )
    }
}
