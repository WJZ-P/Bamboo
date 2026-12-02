//! 多维度压测的玩家分配和过门夹具。
//!
//! Player assignment and the portal fixture for multi-dimension measurements.

use std::{collections::BTreeSet, sync::Mutex};

use mc_bamboo_blocks::{BlockState, state::HORIZONTAL_AXIS};
use mc_bamboo_core::{Axis, BlockPos, DimId, PerDim, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_game::{BenchHooks, BenchWorld};

use crate::scenario::{ScenarioKind, bot_index};

// 门在普通游走玩家的出生点邻域外，只有探针会在计时前后碰到它。
// Keep the portal outside the other bots' spawn neighbourhood.
pub(crate) const PORTAL_ENTRY: (f64, f64, f64) = (34.5, -60.0, 2.5);
pub(crate) const DEFAULT_BOTS: DimensionBots = DimensionBots(PerDim([12, 6, 2]));
const PORTAL_WARMUP_TICKS: i32 = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DimensionBots(PerDim<usize>);

impl DimensionBots {
    pub(crate) fn parse(value: &str) -> Result<Self, String> {
        let invalid = || "--dim-bots needs three counts (overworld,nether,end) totaling 1–10000";
        let counts = value
            .split(',')
            .map(str::parse::<usize>)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| invalid())?;
        let counts: [usize; 3] = counts.try_into().map_err(|_| invalid())?;
        let total = counts.into_iter().try_fold(0usize, usize::checked_add);
        match total {
            Some(1..=10000) => Ok(Self(PerDim(counts))),
            _ => Err(invalid().to_owned()),
        }
    }

    pub(crate) fn total(self) -> usize {
        self.0.0.into_iter().sum()
    }

    fn dimension(self, index: usize) -> Option<DimId> {
        let mut end = 0;
        self.0.iter().find_map(|(dim, count)| {
            end += count;
            (index < end).then_some(dim)
        })
    }
}

struct Plan {
    kind: ScenarioKind,
    counts: DimensionBots,
    placed: BTreeSet<String>,
    portal_ready_at: Option<i32>,
}

static PLAN: Mutex<Option<Plan>> = Mutex::new(None);

pub(crate) fn configure(kind: ScenarioKind, counts: DimensionBots) -> BenchHooks {
    *PLAN.lock().expect("dimension plan lock") = Some(Plan {
        kind,
        counts,
        placed: BTreeSet::new(),
        portal_ready_at: None,
    });
    BenchHooks {
        setup: |_| true,
        tick,
    }
}

fn tick(world: &mut BenchWorld<'_>) {
    let mut guard = PLAN.lock().expect("dimension plan lock");
    let Some(plan) = guard.as_mut() else { return };
    match plan.kind {
        ScenarioKind::Dims3 => place_bots(world, plan),
        ScenarioKind::DimsPortal => prepare_portal(world, plan),
        _ => {}
    }
}

fn place_bots(world: &mut BenchWorld<'_>, plan: &mut Plan) {
    if plan.placed.len() == plan.counts.total() {
        return;
    }
    let spawn = world.spawn_chunk();
    for name in world.landed_player_names() {
        let Some(index) = bot_index(&name) else {
            continue;
        };
        if plan.placed.contains(&name) {
            continue;
        }
        let Some(dim) = plan.counts.dimension(index) else {
            continue;
        };
        // 固定飞行高度为移动留净空；末地从外岛起步，让脚下有自然刷怪的地形。
        // Leave clearance for flight; start in the outer End where natural spawning has terrain.
        let (x, y, z) = match dim {
            DimId::Overworld => (
                f64::from(spawn.x) * 16.0 + 8.5,
                144.0,
                f64::from(spawn.z) * 16.0 + 8.5,
            ),
            DimId::Nether => (8.5, 128.0, 8.5),
            DimId::End => (1536.5, 96.0, 8.5),
        };
        if world.teleport_player_in(&name, dim, Vec3::new(x, y, z)) {
            plan.placed.insert(name);
        }
    }
}

fn prepare_portal(world: &mut BenchWorld<'_>, plan: &mut Plan) {
    if !plan.placed.is_empty() {
        return;
    }
    let Some(name) = world
        .player_names()
        .into_iter()
        .find(|name| bot_index(name) == Some(0))
    else {
        return;
    };
    let tick = world.server_tick();
    let (x, y, z) = PORTAL_ENTRY;
    let entry = Vec3::new(x, y, z);
    if let Some(ready_at) = plan.portal_ready_at {
        if tick >= ready_at && world.teleport_player(&name, entry) {
            tracing::info!(tick, bot = %name, "bench portal entry");
            plan.placed.insert(name);
        }
        return;
    }
    let block = BlockPos::containing(entry);
    if !world.all_loaded(&[block.chunk()]) {
        return;
    }
    let portal = BlockState(blocks::NETHER_PORTAL).with(HORIZONTAL_AXIS, Axis::X);
    for dx in -1..=2 {
        for dy in -1..=3 {
            let frame = matches!(dx, -1 | 2) || matches!(dy, -1 | 3);
            let state = if frame { blocks::OBSIDIAN } else { portal.0 };
            world.set_block(BlockPos::new(block.x + dx, block.y + dy, block.z), state);
        }
    }
    plan.portal_ready_at = Some(tick + PORTAL_WARMUP_TICKS);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dimension_counts_assign_contiguous_bot_indices() {
        let dims = |counts: DimensionBots| {
            (0..=counts.total())
                .map(|index| counts.dimension(index))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            dims(DEFAULT_BOTS),
            [Some(DimId::Overworld); 12]
                .into_iter()
                .chain([Some(DimId::Nether); 6])
                .chain([Some(DimId::End); 2])
                .chain([None])
                .collect::<Vec<_>>()
        );
        assert_eq!(
            dims(DimensionBots::parse("0,1,2").unwrap()),
            [
                Some(DimId::Nether),
                Some(DimId::End),
                Some(DimId::End),
                None
            ]
        );
    }

    #[test]
    fn dimension_counts_reject_invalid_totals_and_shapes() {
        for bad in ["", "0,0,0", "1,2", "1,2,3,4", "1,-1,2", "1,0,10000"] {
            assert!(DimensionBots::parse(bad).is_err(), "{bad}");
        }
        assert!(DimensionBots::parse(&format!("{},1,0", usize::MAX)).is_err());
    }
}
