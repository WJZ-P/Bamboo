//! `BoneMealItem.useOn`：催熟点中的方块，不行时在点中的面前的水里长海草，暖水海洋里还长珊瑚。
//!
//! 创造模式不消耗骨粉。

use mc_bamboo_core::{Axis, BlockPos, Direction};
use mc_bamboo_data::{BlockAncestor, BlockTag, blocks, tags::block_tags};

use crate::{
    context::UseContext,
    interact::InteractionResult,
    level::Effect,
    state::{BlockState, HORIZONTAL_FACING, SupportType},
    world::World,
};

/// `growWaterPlant` 试多少次。
const WATER_PLANT_ATTEMPTS: i32 = 128;
/// 每过这么多次多走一步，越往后长得越远。
const ATTEMPTS_PER_STEP: i32 = 16;
/// 已经有海草的地方十分之一的机会让它长高。
const SEAGRASS_GROWTH_CHANCE: i32 = 10;
/// 长珊瑚的群系里，每次四分之一的机会改从 `#underwater_bonemeals` 里取。
const UNDERWATER_BONEMEAL_CHANCE: i32 = 4;
/// `BiomeTags.PRODUCES_CORALS_FROM_BONEMEAL`（暖水海洋）。
const PRODUCES_CORALS: &str = "minecraft:produces_corals_from_bonemeal";
/// 满格流体的 `getAmount`。
const FULL_FLUID: i32 = 8;

/// `BoneMealItem.useOn`。
///
/// `growCrop` 和 `growWaterPlant` 成功时 `itemStack.shrink(1)`，在催熟之后、粒子之前。
/// 有人监听骨粉事件时，催熟改动的格交给监听方裁定（[`World::fertilize`]）；整次被拒绝
/// 时当成这一步没能施肥。
///
/// `growCrop` and `growWaterPlant` call `itemStack.shrink(1)` on success, after growing and
/// before the particles. With bone meal listeners the changed cells go to them first
/// ([`World::fertilize`]); a refusal counts as that step failing.
pub(super) fn use_on(world: &mut World, ctx: &UseContext) -> InteractionResult {
    let pos = ctx.clicked_pos();
    let player = Some(ctx.actor.uid);
    if world.fertilize(player, pos, |world| grow_crop(world, pos)) == Some(true) {
        crate::durability::shrink_hand(ctx.hand, 1);
        world.push_effect(Effect::BoneMealUsed { pos });
        return InteractionResult::SuccessServer;
    }
    let face = ctx.clicked_face();
    let water = pos.relative(face);
    if world.is_face_sturdy(pos, face, SupportType::Full)
        && world.fertilize(player, water, |world| {
            grow_water_plant(world, water, Some(face))
        }) == Some(true)
    {
        crate::durability::shrink_hand(ctx.hand, 1);
        world.push_effect(Effect::BoneMealUsed { pos: water });
        return InteractionResult::Success;
    }
    InteractionResult::Pass
}

/// `growCrop`：点中的方块能催熟时催熟，成不成功都算用掉了骨粉。
///
/// `growCrop`: a valid bonemeal target counts as used even when the grow roll fails.
pub(crate) fn grow_crop(world: &mut World, pos: BlockPos) -> bool {
    let state = world.block_state(pos);
    if !state.is_a(BlockAncestor::BonemealableBlock) || !state.is_valid_bonemeal_target(world, pos)
    {
        return false;
    }
    if state.is_bonemeal_success(world, pos) {
        state.perform_bonemeal(world, pos);
    }
    true
}

/// 满格的水源方块。
fn is_full_water_block(world: &World, pos: BlockPos) -> bool {
    world.block_state(pos).is(blocks::WATER) && world.fluid_state(pos).amount() == FULL_FLUID
}

/// `growWaterPlant`：从这一格水出发随机走几步，在走到的水里长海草；走到
/// `#produces_corals_from_bonemeal` 的群系里时，第一次在点中的侧面上长墙珊瑚，其余每次
/// 四分之一的机会长珊瑚。
///
/// 发射器传入的 `clickedFace` 是 null，没有第一次的墙珊瑚。
///
/// `growWaterPlant`: walk randomly out from this water and grow seagrass. In a
/// `#produces_corals_from_bonemeal` biome the first attempt grows a wall coral on the clicked
/// side, and each other attempt has a one in four chance of a coral instead.
///
/// A dispenser passes a null `clickedFace` and gets no wall coral from the first attempt.
pub(crate) fn grow_water_plant(world: &mut World, pos: BlockPos, face: Option<Direction>) -> bool {
    if !is_full_water_block(world, pos) {
        return false;
    }
    for attempt in 0..WATER_PLANT_ATTEMPTS {
        if let Some(target) = random_walk(world, pos, attempt / ATTEMPTS_PER_STEP) {
            let face = face.filter(|face| attempt == 0 && face.axis() != Axis::Y);
            let plant = water_plant(world, target, face);
            grow_water_plant_at(world, target, plant);
        }
    }
    true
}

/// 这一次要长的方块。墙珊瑚站不住时最多换四次水平朝向。
///
/// The block this attempt grows. A wall coral that cannot stay turns up to four times.
fn water_plant(world: &World, pos: BlockPos, face: Option<Direction>) -> BlockState {
    let mut plant = BlockState(blocks::SEAGRASS);
    if mc_bamboo_data::in_tag(
        "minecraft:worldgen/biome",
        PRODUCES_CORALS,
        world.biome_id(pos),
    ) {
        if let Some(face) = face {
            plant = random_of(world, block_tags::WALL_CORALS).unwrap_or(plant);
            if plant.has(HORIZONTAL_FACING) {
                plant = plant.with(HORIZONTAL_FACING, face);
            }
        } else if world.random().next_int(UNDERWATER_BONEMEAL_CHANCE) == 0 {
            plant = random_of(world, block_tags::UNDERWATER_BONEMEALS).unwrap_or(plant);
        }
    }
    if plant.is_tagged(block_tags::WALL_CORALS) && plant.has(HORIZONTAL_FACING) {
        for _ in 0..4 {
            if plant.can_survive(world, pos) {
                break;
            }
            let turn = world.random().next_int(4) as usize;
            plant = plant.with(HORIZONTAL_FACING, Direction::HORIZONTAL[turn]);
        }
    }
    plant
}

/// `BuiltInRegistries.BLOCK.getRandomElementOf(tag, random)` 的默认状态；空标签不取数。
///
/// The default state of `BuiltInRegistries.BLOCK.getRandomElementOf(tag, random)`; an empty tag
/// draws nothing.
fn random_of(world: &World, tag: BlockTag) -> Option<BlockState> {
    let blocks = mc_bamboo_data::block_tag(tag.name)?;
    if blocks.is_empty() {
        return None;
    }
    let block = blocks[world.random().next_int(blocks.len() as i32) as usize];
    mc_bamboo_data::blocks::BLOCKS
        .get(block as usize)
        .map(|block| BlockState(block.default_state))
}

/// 随机走 `steps` 步，碰到完整的方块就放弃这一次。
fn random_walk(world: &World, start: BlockPos, steps: i32) -> Option<BlockPos> {
    let mut pos = start;
    for _ in 0..steps {
        let random = world.random();
        let dx = random.next_int(3) - 1;
        let dy = (random.next_int(3) - 1) * random.next_int(3) / 2;
        let dz = random.next_int(3) - 1;
        pos = pos.offset(dx, dy, dz);
        if world.block_state(pos).is_collision_shape_full_block() {
            return None;
        }
    }
    Some(pos)
}

/// 满格的水里放下这株植物；已经是海草时偶尔让它长高。
fn grow_water_plant_at(world: &mut World, pos: BlockPos, plant: BlockState) {
    if !plant.can_survive(world, pos) {
        return;
    }
    let state = world.block_state(pos);
    if is_full_water_block(world, pos) {
        world.set_block_and_update(pos, plant);
    } else if state.is(blocks::SEAGRASS)
        && state.is_valid_bonemeal_target(world, pos)
        && world.random().next_int(SEAGRASS_GROWTH_CHANCE) == 0
    {
        state.perform_bonemeal(world, pos);
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::registries::biome;

    use super::*;
    use crate::{testing::TestLevel, ticks::BlockTicks};

    const START: BlockPos = BlockPos::new(0, 64, 0);

    /// 一池两格深的水，底和西边是石头；从 [`START`] 催一次，数长出来的东西。
    ///
    /// A pool two blocks deep with a stone floor and a stone wall to the west; grow once from
    /// [`START`] and count what came up.
    fn grow(biome: i32, seed: i64, face: Option<Direction>) -> (BlockState, usize, usize) {
        let mut level = TestLevel::new();
        level.biome = biome;
        level.random = crate::LevelRandom::new(seed);
        for x in -8..=8 {
            for z in -8..=8 {
                level.set(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                for y in 64..=65 {
                    let block = if x < 0 { blocks::STONE } else { blocks::WATER };
                    level.set(BlockPos::new(x, y, z), BlockState(block));
                }
            }
        }
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        assert!(grow_water_plant(&mut world, START, face));
        let grown = |tag: BlockTag| {
            let mut count = 0;
            for x in 0..=8 {
                for z in -8..=8 {
                    for y in 64..=65 {
                        let state = world.block_state(BlockPos::new(x, y, z));
                        count += usize::from(state.is_tagged(tag));
                    }
                }
            }
            count
        };
        let corals = grown(block_tags::UNDERWATER_BONEMEALS);
        let seagrass = {
            let mut count = 0;
            for x in 0..=8 {
                for z in -8..=8 {
                    for y in 64..=65 {
                        let state = world.block_state(BlockPos::new(x, y, z));
                        count += usize::from(state.is(blocks::SEAGRASS));
                    }
                }
            }
            count
        };
        (world.block_state(START), corals - seagrass, seagrass)
    }

    /// `BoneMealItem.growWaterPlant`：`#produces_corals_from_bonemeal`（暖水海洋）里点侧面，
    /// 点中的那格一定是朝着那一面的 `#wall_corals`，周围四分之一的机会长珊瑚；平原只长海草；
    /// 发射器（没有面）不保证墙珊瑚。
    ///
    /// `BoneMealItem.growWaterPlant`: in `#produces_corals_from_bonemeal` (warm ocean), clicking
    /// a side always puts a `#wall_corals` block facing that way in the clicked cell and corals
    /// come up around it one time in four; plains grow seagrass only; a dispenser (no face) gets
    /// no guaranteed wall coral.
    #[test]
    fn bone_meal_grows_corals_in_a_warm_ocean_only() {
        let (mut corals, mut seagrass, mut unfaced_walls) = (0, 0, 0);
        for seed in 0..24 {
            let (start, coral, grass) = grow(biome::WARM_OCEAN, seed, Some(Direction::East));
            assert!(start.is_tagged(block_tags::WALL_CORALS), "seed {seed}");
            assert_eq!(start.get(HORIZONTAL_FACING), Direction::East);
            corals += coral;
            seagrass += grass;

            let (start, _, _) = grow(biome::WARM_OCEAN, seed, None);
            unfaced_walls += usize::from(start.is_tagged(block_tags::WALL_CORALS));

            let (start, coral, grass) = grow(biome::PLAINS, seed, Some(Direction::East));
            assert!(start.is(blocks::SEAGRASS) || start.is(blocks::TALL_SEAGRASS));
            assert_eq!(coral, 0);
            assert!(grass > 0);
        }
        assert!(corals > 24 && seagrass > corals, "{corals} / {seagrass}");
        assert!(unfaced_walls < 24);
    }
}
