//! 生成期排下的计划刻，对应 `ProtoChunk` 的 `ProtoChunkTicks`。
//!
//! 官方在 FEATURES 阶段把计划刻记进目标区块（泉水、结构件写下的流体、晶洞裂缝旁的流体、
//! 模板和树的形状更新……），区块变成 `LevelChunk` 后接走，水和岩浆这才开始流。
//! `ProtoChunkTicks.schedule` 存的 `SavedTick` 延迟恒为 0，优先级在生成期都是 `NORMAL`，
//! 同一格同一种只留先到的一条，所以这里只记位置和种类。
//!
//! 交出结果时丢掉一定没有动作的刻，见 [`FeatureWorld::take_ticks`]：海底神殿一个区块
//! 要写几千格水，每格一条，四周全是水源或者砖，执行起来什么也不改。
//!
//! Ticks scheduled during generation, the `ProtoChunkTicks` of a `ProtoChunk`. Vanilla
//! records them on the target chunk during FEATURES (springs, fluids written by structure
//! pieces, fluids next to a geode crack, shape updates of templates and trees, ...) and the
//! `LevelChunk` takes them over, which is what makes the water and lava start flowing.
//! `ProtoChunkTicks.schedule` always stores a delay of 0, every generation tick has priority
//! `NORMAL`, and a position keeps only the first tick of each kind, so a position and a kind
//! are all there is to record.
//!
//! Handing the result back drops ticks that cannot do anything, see
//! [`FeatureWorld::take_ticks`]: an ocean monument writes thousands of water cells per chunk,
//! one tick each, and nearly all of them sit between water sources and bricks.

use std::collections::HashSet;

use mc_bamboo_blocks::{
    BlockState, BlockTicks, behaviour::common::is_free, fluid::Fluid, fluid::can_hold_any_fluid,
};
use mc_bamboo_data::BlockAncestor;

use super::world::FeatureWorld;

/// 一条生成期计划刻；世界坐标。
///
/// One generation tick, in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GeneratedTick {
    pub pos: (i32, i32, i32),
    pub kind: TickKind,
}

/// 计划刻的种类：方块或流体的注册表 ID。
///
/// The kind of a tick: a block or fluid registry ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TickKind {
    Block(u32),
    Fluid(i32),
}

impl GeneratedTick {
    /// 给一格的方块排的刻。
    ///
    /// A tick for the block of `state`.
    pub fn block(pos: (i32, i32, i32), state: u32) -> Self {
        Self {
            pos,
            kind: TickKind::Block(BlockState(state).block_id() as u32),
        }
    }

    /// 给一格的流体排的刻；这个状态没有流体时返回 `None`。
    ///
    /// A tick for the fluid of `state`, `None` when it holds none.
    pub fn fluid(pos: (i32, i32, i32), state: u32) -> Option<Self> {
        let fluid = BlockState(state).fluid();
        Fluid::of(fluid).map(|_| Self {
            pos,
            kind: TickKind::Fluid(fluid.fluid()),
        })
    }

    /// `ticks` 里排着的全部刻，方块在前。
    ///
    /// Every tick queued in `ticks`, block ticks first.
    pub(super) fn queued(ticks: &BlockTicks) -> impl Iterator<Item = Self> {
        let blocks = ticks.pending().map(|tick| Self {
            pos: (tick.pos.x, tick.pos.y, tick.pos.z),
            kind: TickKind::Block(tick.block as u32),
        });
        let fluids = ticks.pending_fluids().map(|tick| Self {
            pos: (tick.pos.x, tick.pos.y, tick.pos.z),
            kind: TickKind::Fluid(tick.fluid),
        });
        blocks.chain(fluids)
    }
}

// 对拍开关：保留没有动作的刻，树叶的刻也照排，得到和官方逐条相同的清单。
// Oracle switch: keep idle ticks and schedule leaf ticks too, giving vanilla's full list.
#[cfg(feature = "perf")]
thread_local! {
    static KEEP_IDLE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// 打开后保留全部生成期计划刻；只给对拍用。
///
/// Keep every generation tick while set; for the oracles only.
#[cfg(feature = "perf")]
pub fn set_keep_idle_ticks(keep: bool) {
    KEEP_IDLE.with(|slot| slot.set(keep));
}

#[cfg(feature = "perf")]
pub(super) fn keep_idle_ticks() -> bool {
    KEEP_IDLE.with(std::cell::Cell::get)
}

#[cfg(not(feature = "perf"))]
pub(super) const fn keep_idle_ticks() -> bool {
    false
}

/// 同一格同一种只留先到的一条，`ProtoChunkTicks.ticksPerPosition`。
///
/// Keep the first tick of each kind per position, `ProtoChunkTicks.ticksPerPosition`.
pub fn dedup_ticks(ticks: &mut Vec<GeneratedTick>) {
    if ticks.len() > 1 {
        let mut seen = HashSet::with_capacity(ticks.len());
        ticks.retain(|&tick| seen.insert(tick));
    }
}

impl FeatureWorld<'_> {
    /// `level.scheduleTick(pos, fluid, 0)`：给这一格现在的流体排刻，没有流体时什么也不做。
    /// 实时世界的 `setBlock` 已经跑过 `onPlace`，流体刻在那里排好了。
    ///
    /// `level.scheduleTick(pos, fluid, 0)` for the fluid now at the position, nothing when
    /// there is none. A live level already scheduled it from `onPlace` inside `setBlock`.
    pub fn schedule_fluid_tick(&mut self, x: i32, y: i32, z: i32) {
        if self.is_live() {
            return;
        }
        if let Some(tick) = GeneratedTick::fluid((x, y, z), self.get_block(x, y, z)) {
            self.record_tick(tick);
        }
    }

    /// 记下一条生成期计划刻。
    ///
    /// Record a generation tick.
    pub(crate) fn record_tick(&mut self, tick: GeneratedTick) {
        if self.is_live() || self.index_of(tick.pos.0 >> 4, tick.pos.2 >> 4).is_none() {
            return;
        }
        self.ticks.push(tick);
    }

    /// 交出记下的计划刻：去掉一定没有动作的，再每格每种只留一条。
    ///
    /// 判断用的是这个中心跑完之后的方块。别的中心之后还可能改同一片地方，所以拿不准的都留下：
    /// 邻格在另一个区块里、现在是实心的，也算拿不准。留下的刻到期时按那时的方块执行。
    ///
    /// Hand over the recorded ticks without those that cannot do anything, one per position
    /// and kind. Judged on the blocks after this center ran; other centers may still change
    /// the area, so doubtful ticks stay, including those whose neighbour is a solid block in
    /// another chunk. A kept tick runs against the blocks of its time.
    pub(super) fn take_ticks(&mut self) -> Vec<GeneratedTick> {
        let mut ticks = std::mem::take(&mut self.ticks);
        if !keep_idle_ticks() {
            ticks.retain(|tick| !is_idle(tick, |x, y, z| self.get_block(x, y, z)));
        }
        dedup_ticks(&mut ticks);
        ticks
    }
}

/// 这条刻现在执行是不是一定什么也不改。`block` 读世界里的一格，读不到的给空气。
///
/// Whether running the tick now certainly changes nothing. `block` reads a cell of the
/// world, air where there is none.
pub fn is_idle(tick: &GeneratedTick, block: impl Fn(i32, i32, i32) -> u32) -> bool {
    let (x, y, z) = tick.pos;
    let state = BlockState(block(x, y, z));
    match tick.kind {
        TickKind::Fluid(fluid) => {
            let here = state.fluid();
            let Some(kind) = Fluid::of(here).filter(|_| here.fluid() == fluid) else {
                return true;
            };
            // 流动的流体要重算自己；源头只往下和四周流。
            // Flowing fluid recomputes itself; a source only spreads down and sideways.
            here.is_source()
                && [(0, -1, 0), (-1, 0, 0), (1, 0, 0), (0, 0, -1), (0, 0, 1)]
                    .into_iter()
                    .all(|(dx, dy, dz)| {
                        let (nx, nz) = (x + dx, z + dz);
                        let next = BlockState(block(nx, y + dy, nz));
                        let fluid = next.fluid();
                        kind.is_same(fluid) && fluid.is_source()
                            || (nx >> 4, nz >> 4) == (x >> 4, z >> 4) && !can_hold_any_fluid(next)
                    })
        }
        TickKind::Block(id) => {
            if state.block_id() as u32 != id {
                return true;
            }
            let falls = state.is_a(BlockAncestor::FallingBlock)
                || state.is_a(BlockAncestor::BrushableBlock);
            falls && !is_free(BlockState(block(x, y - 1, z)))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use mc_bamboo_data::{blocks, registries::fluid, state_cell};

    use super::*;
    use crate::feature::{FeatureChunks, Heightmaps};

    const WATER: TickKind = TickKind::Fluid(fluid::WATER);

    fn tick(pos: (i32, i32, i32), kind: TickKind) -> GeneratedTick {
        GeneratedTick { pos, kind }
    }

    fn block_tick(pos: (i32, i32, i32), state: u32) -> GeneratedTick {
        GeneratedTick::block(pos, state)
    }

    /// 一格一格写出来的世界，没写的都是石头。
    ///
    /// A world given cell by cell, stone everywhere else.
    fn idle(tick: GeneratedTick, cells: &[((i32, i32, i32), u32)]) -> bool {
        let cells: HashMap<_, _> = cells.iter().copied().collect();
        is_idle(&tick, |x, y, z| {
            cells.get(&(x, y, z)).copied().unwrap_or(blocks::STONE)
        })
    }

    #[test]
    fn a_source_is_idle_only_when_nothing_beside_or_below_can_take_it() {
        let at = (5, 10, 5);
        let source = (at, blocks::WATER);
        assert!(idle(tick(at, WATER), &[source]), "四周都是石头");
        assert!(
            idle(tick(at, WATER), &[source, ((5, 11, 5), blocks::AIR)]),
            "上面空着不要紧"
        );
        for next in [(5, 9, 5), (4, 10, 5), (6, 10, 5), (5, 10, 4), (5, 10, 6)] {
            assert!(!idle(tick(at, WATER), &[source, (next, blocks::AIR)]));
            assert!(
                !idle(tick(at, WATER), &[source, (next, blocks::SHORT_GRASS)]),
                "草会被冲掉"
            );
            assert!(
                idle(tick(at, WATER), &[source, (next, blocks::WATER)]),
                "旁边已经是水源"
            );
            assert!(
                !idle(tick(at, WATER), &[source, (next, blocks::WATER + 3)]),
                "旁边的水还在流"
            );
        }
        let flowing = TickKind::Fluid(fluid::FLOWING_WATER);
        assert!(
            !idle(tick(at, flowing), &[(at, blocks::WATER + 3)]),
            "流动的水要重算自己"
        );
        assert!(
            idle(tick(at, WATER), &[(at, blocks::WATER + 3)]),
            "源头的刻不管流动的水"
        );
        assert!(idle(tick(at, WATER), &[(at, blocks::LAVA)]), "流体换了");
        assert!(idle(tick(at, WATER), &[]), "流体没了");
    }

    /// 区块边上：另一个区块里的实心方块之后可能被别的中心改掉，不能据此丢刻；已经是水源的可以。
    ///
    /// At a chunk border a solid block in the other chunk may still be changed by another
    /// center, so it does not make the tick idle; a water source there does.
    #[test]
    fn a_solid_block_in_another_chunk_keeps_the_tick() {
        let at = (15, 10, 5);
        assert!(!idle(tick(at, WATER), &[(at, blocks::WATER)]));
        assert!(idle(
            tick(at, WATER),
            &[(at, blocks::WATER), ((16, 10, 5), blocks::WATER)]
        ));
    }

    #[test]
    fn supported_sand_is_idle_and_hanging_sand_is_not() {
        let at = (5, 10, 5);
        for state in [blocks::SAND, blocks::GRAVEL, blocks::SUSPICIOUS_SAND] {
            assert!(idle(block_tick(at, state), &[(at, state)]));
            for below in [blocks::AIR, blocks::WATER] {
                assert!(!idle(
                    block_tick(at, state),
                    &[(at, state), ((5, 9, 5), below)]
                ));
            }
        }
        assert!(
            !idle(
                block_tick(at, blocks::CLOSED_EYEBLOSSOM),
                &[(at, blocks::CLOSED_EYEBLOSSOM)]
            ),
            "别的方块说不准，都留着"
        );
        assert!(idle(block_tick(at, blocks::SAND), &[]), "方块换了");
    }

    /// 交出结果时去掉没有动作的，同一格同一种只留先到的；3×3 之外的不记。
    ///
    /// Handing back drops the idle ones and keeps the first per position and kind; ticks
    /// outside the 3×3 are not recorded.
    #[test]
    fn finishing_drops_idle_and_duplicate_ticks() {
        let input = FeatureChunks {
            center_x: 0,
            center_z: 0,
            min_y: 0,
            height: 32,
            blocks: std::array::from_fn(|_| vec![vec![state_cell(blocks::STONE); 256]; 32]),
            biomes: std::array::from_fn(|_| vec![vec![0; 64]; 2]),
            heights: std::array::from_fn(|_| Heightmaps::new(0)),
            post_processing: std::array::from_fn(|_| Vec::new()),
        };
        let mut world = FeatureWorld::new(&input, 63, 0).unwrap();
        for (x, open) in [(3, true), (6, false), (20, true)] {
            world.set_block(x, 10, 5, blocks::WATER);
            if open {
                world.set_block(x, 9, 5, blocks::AIR);
            }
            world.schedule_fluid_tick(x, 10, 5);
            world.schedule_fluid_tick(x, 10, 5);
        }
        world.schedule_fluid_tick(3, 9, 5);
        world.record_tick(tick((40, 10, 5), WATER));
        let ticks = world.finish(false).ticks;
        assert_eq!(ticks, [tick((3, 10, 5), WATER), tick((20, 10, 5), WATER)]);
    }
}
