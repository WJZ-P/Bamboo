//! `SnowyBlock`、`GrassBlock`、`MyceliumBlock`，后两个的父类 `SpreadingSnowyBlock` 只多了随机刻。
//! 草方块还能用骨粉：在附近长草和这个群系的花，花草是世界生成的地物，当场放。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, blocks, tags::block_tags};

use crate::{
    behaviour::{
        Behaviour, Plain,
        common::{default_state, field_block},
    },
    context::PlaceContext,
    features,
    state::{BlockState, LAYERS, SNOWY},
    world::World,
};

/// 满格流体的 `getAmount`。
const FULL_FLUID: i32 = 8;
/// 挡光到这个程度（官方的 `getMaxLightLevel`）草就活不下去。
const MAX_LIGHT: i32 = 15;
/// 上面要这么亮才往外蔓延。
const SPREAD_MIN_BRIGHTNESS: i32 = 9;
/// 每次随机刻往外试几次。
const SPREAD_ATTEMPTS: i32 = 4;

/// `SnowyBlock`：上面有雪时换上雪地的贴图。
pub(super) struct Snowy;

/// `isSnowySetting`。
fn is_snowy_setting(above: BlockState) -> bool {
    above.is_tagged(block_tags::SNOW)
}

impl Behaviour for Snowy {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        let above = world.block_state(ctx.clicked_pos().above());
        Some(default_state(block).with(SNOWY, is_snowy_setting(above)))
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        if direction == Direction::Up {
            state.with(SNOWY, is_snowy_setting(neighbor))
        } else {
            Plain.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
        }
    }
}

/// `SpreadingSnowyBlock`：草方块和菌丝。被盖住时退回泥土，够亮时往附近的泥土上蔓延。
pub(super) struct SpreadingSnowy;

/// `canStayAlive`：上面是一层雪、或者透光，而且没有泡在满格的流体里。
fn can_stay_alive(world: &World, pos: BlockPos) -> bool {
    stays_alive_under(world.block_state(pos.above()))
}

/// [`can_stay_alive`] 看上面那一格的部分。
/// The part of [`can_stay_alive`] that looks at the cell above.
fn stays_alive_under(above: BlockState) -> bool {
    if above.is(blocks::SNOW) && above.get(LAYERS) == 1 {
        return true;
    }
    if above.fluid().amount() == FULL_FLUID {
        return false;
    }
    above.light_dampening_from_plain_block_below() < MAX_LIGHT
}

/// `canPropagate`：活得下去，上面也没有水。能蔓延时交回上面那一格的状态，随后的
/// `isSnowySetting` 直接用它：官方读了三次同一格，中间没有写，读一次结果相同。
///
/// `canPropagate`: alive, with no water above. When it can spread, hand back the
/// state above for the `isSnowySetting` that follows: vanilla reads that cell three
/// times with no write in between, so one read gives the same answer.
fn propagation_above(world: &World, pos: BlockPos) -> Option<BlockState> {
    let above = world.block_state(pos.above());
    (stays_alive_under(above) && !above.fluid().is_water()).then_some(above)
}

impl SpreadingSnowy {
    /// 往附近随机挑四次，挑中上面透光的泥土就把它变成自己。
    fn spread(state: BlockState, world: &mut World, pos: BlockPos, base: BlockState) {
        let spread = state.default_state();
        for _ in 0..SPREAD_ATTEMPTS {
            let random = world.random();
            let dx = random.next_int(3) - 1;
            let dy = random.next_int(5) - 3;
            let dz = random.next_int(3) - 1;
            let target = pos.offset(dx, dy, dz);
            if world.block_state(target).is_same_block(base)
                && let Some(above) = propagation_above(world, target)
            {
                let grown = spread.with(SNOWY, is_snowy_setting(above));
                if !world.vetoes_spread(pos, target, grown) {
                    world.set_block_and_update(target, grown);
                }
            }
        }
    }
}

impl Behaviour for SpreadingSnowy {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        Snowy.state_for_placement(block, ctx, world)
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        Snowy.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn random_tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        let base = default_state(field_block(state.block(), "baseBlock"));
        if !can_stay_alive(world, pos) {
            if !world.vetoes_fade(pos, base) {
                world.set_block_and_update(pos, base);
            }
        } else if world.max_local_raw_brightness(pos.above()) >= SPREAD_MIN_BRIGHTNESS {
            Self::spread(state, world, pos, base);
        }
    }
}

/// `GrassBlock.performBonemeal` 试多少次。
const GRASS_BONEMEAL_ATTEMPTS: i32 = 128;
/// 每过这么多次多走一步，越往后长得越远。
const GRASS_ATTEMPTS_PER_STEP: i32 = 16;
/// `placeBonemealEffect`：已经是草时这个概率让它长高（官方是 float 比较）。
const GROW_TALL_GRASS_CHANCE: f32 = 0.1;
/// `placeBonemealEffect`：这个概率长群系的花，否则长草（float 比较）。
const PLACE_FLOWER_CHANCE: f32 = 0.125;
/// `VegetationPlacements.GRASS_BONEMEAL`。
const GRASS_BONEMEAL: &str = "minecraft:grass_bonemeal";

/// `GrassBlock`：`SpreadingSnowyBlock` 加上骨粉。
///
/// `GrassBlock`: `SpreadingSnowyBlock` plus bone meal.
pub(super) struct Grass;

impl Grass {
    /// `stopBonemealSpread`：下面不是草方块，或者这一格的碰撞箱是整格。
    ///
    /// `stopBonemealSpread`: the block below is not this grass block, or this cell's
    /// collision shape is a full block.
    fn stops_spread(state: BlockState, world: &World, pos: BlockPos) -> bool {
        !world.block_state(pos.below()).is_same_block(state)
            || world.block_state(pos).is_collision_shape_full_block()
    }

    /// `placeBonemealEffect`：已经是草时偶尔长高；空气里八分之一长这个群系的花，其余长草。
    ///
    /// `placeBonemealEffect`: existing short grass sometimes grows tall; in air one in
    /// eight grows a flower of this biome, the rest grow grass.
    fn place_effect(world: &mut World, pos: BlockPos) {
        let current = world.block_state(pos);
        if current.is(blocks::SHORT_GRASS)
            && world.random().next_float() < GROW_TALL_GRASS_CHANCE
            && current.is_valid_bonemeal_target(world, pos)
        {
            current.perform_bonemeal(world, pos);
        }
        if !current.is_air() || !world.is_inside_build_height(pos.y) {
            return;
        }
        if world.random().next_float() < PLACE_FLOWER_CHANCE {
            let flowers = features::bone_meal_flowers(world.biome_id(pos));
            if flowers.is_empty() {
                return;
            }
            // `Util.getRandom(list, random)`：`nextInt(size)`。
            let index = world.random().next_int(flowers.len() as i32) as usize;
            features::place_feature(world, &flowers[index], pos);
        } else {
            features::place_placed_feature(world, GRASS_BONEMEAL, pos);
        }
    }
}

impl Behaviour for Grass {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        SpreadingSnowy.state_for_placement(block, ctx, world)
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        SpreadingSnowy.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn random_tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        SpreadingSnowy.random_tick(state, world, pos);
    }

    /// 上面是空气，而且还在世界里。不取随机数。
    ///
    /// The cell above is air and inside the world. No draws.
    fn is_valid_bonemeal_target(&self, _state: BlockState, world: &World, pos: BlockPos) -> bool {
        world.block_state(pos.above()).is_air() && world.is_inside_build_height(pos.y + 1)
    }

    fn is_bonemeal_success(&self, _state: BlockState, _world: &World, _pos: BlockPos) -> bool {
        true
    }

    /// `GrassBlock.performBonemeal`：从上面一格出发试 128 次，第 `i` 次随机走 `i / 16` 步，
    /// 走出草地或撞上整格方块就放弃这一次，走完在那一格放草或花。
    ///
    /// `GrassBlock.performBonemeal`: 128 tries from the cell above; try `i` takes `i / 16`
    /// random steps, gives up on leaving the grass or hitting a full block, and otherwise
    /// places grass or a flower where it ends.
    fn perform_bonemeal(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        let above = pos.above();
        'attempts: for attempt in 0..GRASS_BONEMEAL_ATTEMPTS {
            let mut target = above;
            for _ in 0..attempt / GRASS_ATTEMPTS_PER_STEP {
                let random = world.random();
                let dx = random.next_int_between_inclusive(-1, 1);
                let dy = random.next_int_between_inclusive(-1, 1) * random.next_int(3) / 2;
                let dz = random.next_int_between_inclusive(-1, 1);
                target = target.offset(dx, dy, dz);
                if Self::stops_spread(state, world, target) {
                    continue 'attempts;
                }
            }
            Self::place_effect(world, target);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BlockTicks, testing::TestLevel};

    /// 草往四周的泥土上蔓延：上面是一层雪的泥土长成带雪的草，上面是空气的长成普通草，
    /// 泡在水下、压在石头下的不长。上面那一格只读一次，判断和 `isSnowySetting` 都用它。
    ///
    /// Grass spreads onto the dirt around it: dirt under one snow layer becomes snowy
    /// grass, dirt under air plain grass, and dirt under water or stone stays. The cell
    /// above is read once, for both the checks and `isSnowySetting`.
    #[test]
    fn spread_reads_the_cell_above_its_target() {
        let grass = BlockPos::new(0, 64, 0);
        let snowy = BlockPos::new(1, 64, 0);
        let open = BlockPos::new(-1, 64, 0);
        let wet = BlockPos::new(0, 64, 1);
        let covered = BlockPos::new(0, 64, -1);
        let mut level = TestLevel::new();
        level.set(grass, BlockState(blocks::GRASS_BLOCK));
        for pos in [snowy, open, wet, covered] {
            level.set(pos, BlockState(blocks::DIRT));
        }
        level.set(snowy.above(), BlockState(blocks::SNOW).with(LAYERS, 1));
        level.set(wet.above(), BlockState(blocks::WATER));
        level.set(covered.above(), BlockState(blocks::STONE));
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for _ in 0..400 {
                let state = world.block_state(grass);
                state.random_tick(&mut world, grass);
            }
        }
        assert_eq!(
            level.get(snowy),
            BlockState(blocks::GRASS_BLOCK).with(SNOWY, true)
        );
        assert_eq!(
            level.get(open),
            BlockState(blocks::GRASS_BLOCK).with(SNOWY, false)
        );
        assert_eq!(level.get(wet), BlockState(blocks::DIRT));
        assert_eq!(level.get(covered), BlockState(blocks::DIRT));
    }
}
