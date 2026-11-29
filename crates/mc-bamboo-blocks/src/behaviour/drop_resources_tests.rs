//! 官方直接调 `Block.dropResources`、不经过 `Level.destroyBlock` 的那几处：活塞弹掉方块、
//! 水冲掉方块、中继器 / 铁轨 / 红石线失去支撑、树叶腐烂、雪融化、海绵吸掉海带、吃带蜡烛的蛋糕。
//! 这些地方以前只把方块换成空气，掉落物没了。
//!
//! The places where vanilla calls `Block.dropResources` directly instead of going through
//! `Level.destroyBlock`: a piston popping a block, water washing a block away, a diode / rail /
//! redstone wire losing its support, decaying leaves, melting snow, a sponge absorbing kelp and
//! eating a candle cake. They used to write air without dropping anything.

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{blocks, items, registries::fluid};
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    BlockTicks,
    state::{BlockState, DISTANCE, FACING},
    testing::{TestLevel, actor_holding, top_hit, use_item},
    world::{UPDATE_ALL, World},
};

const POS: BlockPos = BlockPos::new(0, 64, 0);

/// 假世界的战利品表：每次 `getDrops` 都给这一堆。
///
/// The fake level's loot: every `getDrops` yields this stack.
fn loot() -> ItemStack {
    ItemStack::new(items::STICK, 1)
}

fn level_with_loot() -> TestLevel {
    let mut level = TestLevel::new();
    level.loot = vec![loot()];
    level
}

/// 掉落算过一次，掉落堆成了一个物品实体。返回算掉落时已经写过几格。
///
/// The loot was rolled once and became one item entity. Returns how many blocks had been
/// written when it was rolled.
fn assert_dropped(level: &TestLevel) -> usize {
    let drops: Vec<_> = level
        .drop_order
        .iter()
        .filter(|(what, _)| *what == "drops")
        .collect();
    assert_eq!(drops.len(), 1, "getDrops calls: {:?}", level.drop_order);
    let stacks: Vec<_> = level
        .entities()
        .iter()
        .filter_map(|entity| entity.ground().map(|item| item.stack.clone()))
        .collect();
    assert_eq!(stacks, [loot()]);
    drops[0].1
}

/// 掉落算在那一格被换掉之前：战利品表还读得到原来的方块和方块实体。
///
/// The loot is rolled before the block is replaced, so the table still sees the block and its
/// block entity.
fn assert_dropped_before_removal(level: &TestLevel, removed: BlockPos) {
    let writes_before = assert_dropped(level);
    let removal = level
        .writes
        .iter()
        .position(|(pos, _)| *pos == removed)
        .expect("the block was replaced");
    assert!(writes_before <= removal, "drops come before the write");
}

#[test]
fn a_piston_popping_a_block_drops_it() {
    let mut level = level_with_loot();
    let base = BlockState(blocks::PISTON).with(FACING, Direction::Up);
    level.set(POS, base);
    level.set(POS.below(), BlockState(blocks::REDSTONE_BLOCK));
    level.set(POS.above(), BlockState(blocks::TORCH));

    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    world.block_event(POS, base.block(), 0, Direction::Up.id());
    world.run_block_events();
    drop(world);

    assert!(level.get(POS.above()).is(blocks::MOVING_PISTON));
    assert_dropped_before_removal(&level, POS.above());
}

#[test]
fn water_washing_a_block_away_drops_it() {
    let mut level = level_with_loot();
    let torch = POS.relative(Direction::East);
    level.set(POS, BlockState(blocks::WATER));
    for pos in [POS, torch] {
        level.set(pos.below(), BlockState(blocks::STONE));
    }
    // 另外三面挡住，水只往火把那边流。
    // Wall off the other three sides so the water only flows towards the torch.
    for side in [Direction::West, Direction::North, Direction::South] {
        level.set(POS.relative(side), BlockState(blocks::STONE));
    }
    level.set(torch, BlockState(blocks::TORCH));

    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    crate::fluid::tick(&mut world, POS, fluid::WATER);
    drop(world);

    assert!(level.get(torch).is(blocks::WATER));
    assert_dropped_before_removal(&level, torch);
}

/// 没有支撑的方块收到邻居更新：掉落，然后消失。
///
/// An unsupported block gets a neighbour update: it drops, then disappears.
fn unsupported_block_drops(block: u32) {
    let mut level = level_with_loot();
    let state = BlockState(block);
    level.set(POS, state);

    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    state.neighbor_changed(&mut world, POS, state.block());
    drop(world);

    assert!(level.get(POS).is_air());
    assert_dropped_before_removal(&level, POS);
}

#[test]
fn an_unsupported_repeater_drops() {
    unsupported_block_drops(blocks::REPEATER);
}

#[test]
fn an_unsupported_comparator_drops() {
    unsupported_block_drops(blocks::COMPARATOR);
}

#[test]
fn an_unsupported_rail_drops() {
    unsupported_block_drops(blocks::POWERED_RAIL);
}

#[test]
fn an_unsupported_redstone_wire_drops() {
    unsupported_block_drops(blocks::REDSTONE_WIRE);
}

#[test]
fn decaying_leaves_drop() {
    let mut level = level_with_loot();
    let leaves = BlockState(blocks::OAK_LEAVES).with(DISTANCE, 7);
    level.set(POS, leaves);

    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    leaves.random_tick(&mut world, POS);
    drop(world);

    assert!(level.get(POS).is_air());
    assert_dropped_before_removal(&level, POS);
}

#[test]
fn melting_snow_drops() {
    let mut level = level_with_loot();
    level.light = Some((15, 15));
    let snow = BlockState(blocks::SNOW);
    level.set(POS.below(), BlockState(blocks::STONE));
    level.set(POS, snow);

    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    snow.random_tick(&mut world, POS);
    drop(world);

    assert!(level.get(POS).is_air());
    assert_dropped_before_removal(&level, POS);
}

#[test]
fn a_sponge_absorbing_kelp_drops_it() {
    let mut level = level_with_loot();
    let kelp = POS.relative(Direction::East);
    level.set(kelp.below(), BlockState(blocks::STONE));
    level.set(kelp, BlockState(blocks::KELP));

    let mut ticks = BlockTicks::new();
    let mut world = World::new(&mut level, &mut ticks);
    world.set_block(POS, BlockState(blocks::SPONGE), UPDATE_ALL);
    drop(world);

    assert!(level.get(kelp).is_air());
    assert_dropped_before_removal(&level, kelp);
}

/// 吃带蜡烛的蛋糕：蛋糕变成吃了一口的普通蛋糕，然后蜡烛掉下来。官方在 `CakeBlock.eat`
/// 之后才 `dropResources`，掉落用的是传进去的旧状态。
///
/// Eating a candle cake leaves a plain cake with one bite taken, then drops the candle. Vanilla
/// calls `dropResources` after `CakeBlock.eat`, with the old state it was handed.
#[test]
fn eating_a_candle_cake_drops_the_candle() {
    let mut level = level_with_loot();
    level.set(POS.below(), BlockState(blocks::STONE));
    level.set(POS, BlockState(blocks::CANDLE_CAKE));

    use_item(&mut level, &actor_holding(items::AIR), top_hit(POS));

    assert!(level.get(POS).is(blocks::CAKE));
    assert_eq!(assert_dropped(&level), 1);
}
