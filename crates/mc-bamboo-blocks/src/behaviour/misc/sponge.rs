//! `SpongeBlock` 和 `WetSpongeBlock`。湿海绵只在水会蒸发的维度（下界）有行为：放下就干。
//!
//! `SpongeBlock` and `WetSpongeBlock`. A wet sponge only acts where water evaporates
//! (the Nether): it dries as soon as it is placed.

use std::collections::{HashSet, VecDeque};

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, BlockAncestor, blocks, items, sounds::sound_event};

use crate::{
    behaviour::Behaviour,
    state::BlockState,
    world::{UPDATE_CLIENTS, World},
};

/// `SpongeBlock`。
pub(super) struct Sponge;

/// `MAX_DEPTH`。
const MAX_DEPTH: i32 = 6;
/// `MAX_COUNT` 加上海绵自己。
const MAX_VISITED: i32 = 65;

/// `removeWaterBreadthFirstSearch` 里处理一格的部分：这一格的水没了就继续往外找。
fn absorb(world: &mut World, pos: BlockPos) -> bool {
    let state = world.block_state(pos);
    if !state.fluid().is_water() {
        return false;
    }
    // 官方用空的 `user` 舀水，所以屏障里的水吸不走。
    if state.is_a(BlockAncestor::BucketPickup)
        && state.pickup_block(world, pos, false) != items::AIR
    {
        return true;
    }
    let removable = state.is_a(BlockAncestor::LiquidBlock)
        || state.is(blocks::KELP)
        || state.is(blocks::KELP_PLANT)
        || state.is(blocks::SEAGRASS)
        || state.is(blocks::TALL_SEAGRASS);
    if removable {
        // 海带和海草走 `dropResources`，水方块不掉东西。
        // Kelp and seagrass go through `dropResources`; a liquid block drops nothing.
        if !state.is_a(BlockAncestor::LiquidBlock) {
            world.drop_resources(state, pos);
        }
        world.set_block_and_update(pos, BlockState::AIR);
    }
    removable
}

/// [`absorb`] 会不会吸走这一格，只读。舀水用的是空的 `user`，屏障里的水舀不走；
/// 舀不走的流动水会落进 `LiquidBlock` 那一支。
///
/// Whether [`absorb`] would drain this cell, without writing. The bucket pickup has no
/// user, so a barrier keeps its water; flowing water falls through to the `LiquidBlock` arm.
fn absorbs(state: BlockState) -> bool {
    state.fluid().is_water()
        && (state.is_a(BlockAncestor::BucketPickup) && !state.is(blocks::BARRIER)
            || state.is_a(BlockAncestor::LiquidBlock)
            || state.is(blocks::KELP)
            || state.is(blocks::KELP_PLANT)
            || state.is(blocks::SEAGRASS)
            || state.is(blocks::TALL_SEAGRASS))
}

/// 和 [`remove_water`] 一样的搜索，但只读：返回会被吸干的格，按吸的顺序。
///
/// The same search as [`remove_water`], read-only: the cells it would drain, in order.
fn cells_to_drain(world: &World, start: BlockPos) -> Vec<BlockPos> {
    let mut nodes = VecDeque::from([(start, 0)]);
    let mut visited = HashSet::new();
    let mut cells = Vec::new();
    let mut count = 0;
    while let Some((pos, depth)) = nodes.pop_front() {
        if !visited.insert(pos) || pos != start && !absorbs(world.block_state(pos)) {
            continue;
        }
        if pos != start {
            cells.push(pos);
        }
        count += 1;
        if count >= MAX_VISITED {
            break;
        }
        if depth < MAX_DEPTH {
            nodes.extend(Direction::ALL.map(|side| (pos.relative(side), depth + 1)));
        }
    }
    cells
}

/// 有人监听海绵事件时（Paper 的 `SpongeAbsorbEvent`）：先只读地算出要吸干的格交给监听方，
/// 再按顺序吸留下的格；拒绝时一格不吸、海绵不湿。
///
/// With sponge listeners (`SpongeAbsorbEvent`): compute the cells read-only, let listeners
/// narrow or veto them, then drain the kept cells in order.
fn remove_water_watched(world: &mut World, start: BlockPos) -> bool {
    let mut cells = cells_to_drain(world, start);
    if cells.is_empty()
        || world.vetoes(crate::block_hooks::BlockChange::Sponge {
            pos: start,
            cells: &mut cells,
        })
    {
        return false;
    }
    let mut drained = false;
    for pos in cells {
        drained |= absorb(world, pos);
    }
    drained
}

/// `removeWaterBreadthFirstSearch`：`BlockPos.breadthFirstTraversal`，吸到水时返回真。
fn remove_water(world: &mut World, start: BlockPos) -> bool {
    if world.watches(crate::block_hooks::SPONGE) {
        return remove_water_watched(world, start);
    }
    let mut nodes = VecDeque::from([(start, 0)]);
    let mut visited = HashSet::new();
    let mut count = 0;
    while let Some((pos, depth)) = nodes.pop_front() {
        if !visited.insert(pos) || pos != start && !absorb(world, pos) {
            continue;
        }
        count += 1;
        if count >= MAX_VISITED {
            break;
        }
        if depth < MAX_DEPTH {
            nodes.extend(Direction::ALL.map(|side| (pos.relative(side), depth + 1)));
        }
    }
    count > 1
}

/// `tryAbsorbWater`。
fn try_absorb_water(world: &mut World, pos: BlockPos) {
    if remove_water(world, pos) {
        world.set_block(pos, BlockState(blocks::WET_SPONGE), UPDATE_CLIENTS);
        world.play_block_sound(pos, sound_event("minecraft:block.sponge.absorb"), 1.0, 1.0);
    }
}

impl Behaviour for Sponge {
    fn on_place(&self, state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
        if !old.is_same_block(state) {
            try_absorb_water(world, pos);
        }
    }

    fn neighbor_changed(
        &self,
        _state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _source: &'static Block,
    ) {
        try_absorb_water(world, pos);
    }
}

/// `WetSpongeBlock`。
pub(super) struct WetSponge;

impl Behaviour for WetSponge {
    /// `WetSpongeBlock.onPlace`：水会蒸发时换成干海绵，发 2009 号事件（烟），再放
    /// `wet_sponge.dries`，音调 `(1 + nextFloat() * 0.2) * 0.7`。官方不看旧状态。
    ///
    /// `WetSpongeBlock.onPlace`: where water evaporates it becomes a dry sponge, fires
    /// level event 2009 (smoke) and plays `wet_sponge.dries` at pitch
    /// `(1 + nextFloat() * 0.2) * 0.7`. Vanilla ignores the old state.
    fn on_place(&self, _state: BlockState, world: &mut World, pos: BlockPos, _old: BlockState) {
        if !world.water_evaporates(pos) {
            return;
        }
        world.set_block_and_update(pos, BlockState(blocks::SPONGE));
        world.level_event(2009, pos, 0);
        let pitch = (1.0 + world.random().next_float() * 0.2) * 0.7;
        world.play_block_sound(
            pos,
            sound_event("minecraft:block.wet_sponge.dries"),
            1.0,
            pitch,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, behaviour::misc::test_support::set, testing::TestLevel};

    const CENTER: BlockPos = BlockPos::new(0, 64, 0);

    /// 放下的海绵会被第一格水的邻居更新再触发一次，一次放置不止吸 64 格。
    /// 这里不放海绵，只看一轮搜索的上限，随机的场景凑不出这么多水。
    #[test]
    fn one_search_stops_after_sixty_four_blocks() {
        const RADIUS: i32 = 8;
        let mut level = TestLevel::new();
        for x in -RADIUS..=RADIUS {
            for y in -RADIUS..=RADIUS {
                for z in -RADIUS..=RADIUS {
                    level.set(CENTER.offset(x, y, z), BlockState::WATER);
                }
            }
        }
        level.set(CENTER, BlockState::AIR);
        let mut ticks = BlockTicks::new();
        assert!(remove_water(
            &mut World::new(&mut level, &mut ticks),
            CENTER
        ));
        let drained = level.writes.iter().filter(|(_, state)| state.is_air());
        assert_eq!(drained.count(), 64);
    }

    /// 下界的 `water_evaporates`：放下的湿海绵马上变干，主世界的不变。
    ///
    /// A wet sponge dries as soon as it is placed in the Nether, not in the overworld.
    #[test]
    fn a_wet_sponge_dries_in_the_nether() {
        let mut nether = TestLevel::new();
        nether.dimension = &mc_bamboo_data::dimension::NETHER;
        set(&mut nether, CENTER, BlockState(blocks::WET_SPONGE));
        assert_eq!(nether.get(CENTER), BlockState(blocks::SPONGE));
        let mut overworld = TestLevel::new();
        set(&mut overworld, CENTER, BlockState(blocks::WET_SPONGE));
        assert_eq!(overworld.get(CENTER), BlockState(blocks::WET_SPONGE));
    }

    #[test]
    fn a_sponge_reaches_six_blocks_along_a_line() {
        let mut level = TestLevel::new();
        for x in 1..=9 {
            level.set(CENTER.offset(x, 0, 0), BlockState::WATER);
        }
        set(&mut level, CENTER, BlockState(blocks::SPONGE));
        assert!(level.get(CENTER.offset(6, 0, 0)).is_air());
        assert_eq!(level.get(CENTER.offset(7, 0, 0)), BlockState::WATER);
    }

    #[test]
    fn a_dry_sponge_stays_dry() {
        let mut level = TestLevel::new();
        set(&mut level, CENTER, BlockState(blocks::SPONGE));
        assert!(level.get(CENTER).is(blocks::SPONGE));
    }
}
