//! `IceBlock` 和它的子类 `FrostedIceBlock`：冰在亮的地方化成水，霜冰一级级化掉。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, blocks};

use crate::{
    behaviour::Behaviour,
    state::{AGE_3, BlockState},
    world::{UPDATE_CLIENTS, World},
};

/// `FrostedIceBlock.MAX_AGE`：到这一级再化就变成水。
const MAX_AGE: i32 = 3;
/// `NEIGHBORS_TO_AGE`：同种邻居少于这个数时一定会化。
const NEIGHBORS_TO_AGE: usize = 4;
/// `NEIGHBORS_TO_MELT`。
const NEIGHBORS_TO_MELT: usize = 2;
/// 冰要比这个亮（减去它自己挡的光）才化。
const MELT_BRIGHTNESS: i32 = 11;
/// 霜冰放下后第一次化的延迟，`Mth.nextInt(random, 60, 120)`。
const FIRST_MELT_DELAY: (i32, i32) = (60, 120);
/// 之后每一级之间的延迟，`Mth.nextInt(random, 20, 40)`。
const MELT_DELAY: (i32, i32) = (20, 40);

/// `IceBlock.melt`：水会蒸发的维度（下界）里直接 `removeBlock`，别处化成水、通知邻居，再发
/// 无源的 `BLOCK_DESTROY`，受影响状态是化掉的冰。
///
/// `IceBlock.melt`: `removeBlock` where water evaporates (the Nether), otherwise water,
/// a neighbour update and a sourceless `BLOCK_DESTROY` carrying the melted ice.
///
/// 世界方块事件拒绝时不化，返回假。 / Returns false when a listener vetoes the fade.
fn melt(state: BlockState, world: &mut World, pos: BlockPos) -> bool {
    let evaporates = world.water_evaporates(pos);
    let into = if evaporates {
        BlockState::AIR
    } else {
        BlockState::WATER
    };
    if world.vetoes_fade(pos, into) {
        return false;
    }
    if evaporates {
        world.remove_block(pos);
        return true;
    }
    let water = into;
    world.set_block_and_update(pos, water);
    world.neighbor_changed(pos, water.block());
    world.game_event_at_block(
        crate::game_event::GameEvent::BlockDestroy,
        pos,
        None,
        Some(state),
    );
    true
}

/// `IceBlock.randomTick`：方块光够亮就化。
fn melt_in_block_light(state: BlockState, world: &mut World, pos: BlockPos) {
    if world.block_light(pos) > MELT_BRIGHTNESS - i32::from(state.light_dampening()) {
        melt(state, world, pos);
    }
}

/// `IceBlock`。
pub(super) struct Ice;

impl Behaviour for Ice {
    fn random_tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        melt_in_block_light(state, world, pos);
    }
}

/// `FrostedIceBlock`。
pub(super) struct FrostedIce;

/// `fewerNeigboursThan`。
fn has_fewer_neighbours(state: BlockState, world: &World, pos: BlockPos, limit: usize) -> bool {
    Direction::ALL
        .into_iter()
        .filter(|&side| world.block_state(pos.relative(side)).is_same_block(state))
        .count()
        < limit
}

/// `Mth.nextInt(random, min, max)` 刻以后再化一次。
fn schedule_melt(world: &mut World, pos: BlockPos, (min, max): (i32, i32)) {
    let delay = world.random().mth_next_int(min, max);
    world.schedule_tick(pos, BlockState(blocks::FROSTED_ICE).block(), delay);
}

/// `slightlyMelt`：长一级，已经是最后一级时化成水，返回真。
/// 世界方块事件拒绝时什么都不改，返回假，调用方照常排下一次。
///
/// A vetoed fade changes nothing and returns false, so the caller reschedules as usual.
fn slightly_melt(state: BlockState, world: &mut World, pos: BlockPos) -> bool {
    let age = state.get(AGE_3);
    if age < MAX_AGE {
        let aged = state.with(AGE_3, age + 1);
        if !world.vetoes_fade(pos, aged) {
            world.set_block(pos, aged, UPDATE_CLIENTS);
        }
        false
    } else {
        melt(state, world, pos)
    }
}

/// 自己化掉以后，周围还没到最后一级的霜冰各长一级、过一会儿再化。
fn melt_neighbours(state: BlockState, world: &mut World, pos: BlockPos) {
    for side in Direction::ALL {
        let neighbor_pos = pos.relative(side);
        let neighbor = world.block_state(neighbor_pos);
        if neighbor.is_same_block(state) && !slightly_melt(neighbor, world, neighbor_pos) {
            schedule_melt(world, neighbor_pos, MELT_DELAY);
        }
    }
}

impl Behaviour for FrostedIce {
    fn on_place(&self, _state: BlockState, world: &mut World, pos: BlockPos, _old: BlockState) {
        schedule_melt(world, pos, FIRST_MELT_DELAY);
    }

    fn neighbor_changed(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        source: &'static Block,
    ) {
        if BlockState(source.default_state).is(blocks::FROSTED_ICE)
            && has_fewer_neighbours(state, world, pos, NEIGHBORS_TO_MELT)
        {
            melt(state, world, pos);
        }
    }

    /// 三分之一的机会，或者同种邻居少的时候，够亮就化一级。主世界看天空和方块光里亮的那个。
    fn tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if world.random().next_int(3) == 0
            || has_fewer_neighbours(state, world, pos, NEIGHBORS_TO_AGE)
        {
            let threshold = MELT_BRIGHTNESS - state.get(AGE_3) - i32::from(state.light_dampening());
            if world.max_local_raw_brightness(pos) > threshold && slightly_melt(state, world, pos) {
                melt_neighbours(state, world, pos);
                return;
            }
        }
        schedule_melt(world, pos, MELT_DELAY);
    }

    /// 继承 `IceBlock.randomTick`。
    fn random_tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        melt_in_block_light(state, world, pos);
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::dimension::{NETHER, OVERWORLD};

    use super::*;
    use crate::{BlockTicks, testing::TestLevel};

    /// `IceBlock.melt`：主世界化成水，下界（`water_evaporates`）直接没了。
    ///
    /// Ice melts into water in the overworld and vanishes in the Nether.
    #[test]
    fn ice_melts_away_in_the_nether() {
        let pos = BlockPos::new(0, 64, 0);
        for (dimension, expected) in [(&OVERWORLD, BlockState::WATER), (&NETHER, BlockState::AIR)] {
            let mut level = TestLevel::new();
            level.dimension = dimension;
            level.light = Some((0, 15));
            let ice = BlockState(blocks::ICE);
            level.set(pos, ice);
            let mut ticks = BlockTicks::new();
            Ice.random_tick(ice, &mut World::new(&mut level, &mut ticks), pos);
            assert_eq!(level.get(pos), expected, "{}", dimension.key);
        }
    }
}
