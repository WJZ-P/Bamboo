//! `/clone` 最后把源区排着的方块计划刻抄过去（官方 `LevelTicks.copyAreaFrom`）。
//!
//! `/clone` ends by copying the block ticks scheduled in the source (vanilla
//! `LevelTicks.copyAreaFrom`).

use mc_bamboo_blocks::{BlockState, TickPriority, state};
use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::Tag;

use super::entity_tests::contents;
use crate::{
    command::test_support::Scene, global_port::GlobalPort, interaction::run_block_ticks,
    region::Region,
};

const COUNT: &str = "repeating_command_block{Command:\"scoreboard players add #total result 1\"}";

fn scene() -> Scene {
    let mut scene = Scene::new(&[("Op", 2)]);
    scene.run("scoreboard objectives add result dummy");
    scene.run("scoreboard players set #total result 0");
    scene
}

fn tick(scene: &mut Scene) {
    scene.region.advance_tick();
    let mut port = GlobalPort::Direct(&mut scene.global);
    run_block_ticks(&mut port, &mut scene.region);
}

fn total(scene: &mut Scene) -> i32 {
    scene.run("scoreboard players get #total result").1.unwrap()
}

/// 这一格排着的方块计划刻：还有几刻、优先级。
///
/// The block ticks scheduled in a cell: ticks left and priority.
fn waiting(region: &Region, pos: BlockPos) -> Vec<(i64, TickPriority)> {
    let now = region.tick.game_time();
    region
        .block_ticks
        .pending()
        .filter(|tick| tick.pos == pos)
        .map(|tick| (tick.trigger_tick - now, tick.priority))
        .collect()
}

/// 命令方块最近一次在哪一刻执行。
///
/// The tick a command block last ran in.
fn last_execution(region: &Region, pos: BlockPos) -> Option<i64> {
    contents(region, pos)?
        .into_iter()
        .find_map(|(key, tag)| match tag {
            Tag::Long(at) if key == "LastExecution" => Some(at),
            _ => None,
        })
}

/// 供电的循环命令方块复制以后接着每刻跑，搬走的也是，原来那一格不再跑。
///
/// A powered repeating command block keeps running every tick once copied, and once moved,
/// where the old cell stops.
#[test]
fn a_copied_repeating_command_block_keeps_running() {
    for (mode, running) in [
        ("", 2),
        (" strict", 2),
        (" masked", 2),
        (" replace force", 2),
        (" filtered repeating_command_block", 2),
        (" strict masked move", 1),
        (" replace move", 1),
    ] {
        let mut scene = scene();
        scene.run(&format!("setblock 2 -60 2 {COUNT}"));
        scene.run("setblock 2 -61 2 redstone_block");
        for expected in 1..=2 {
            tick(&mut scene);
            assert_eq!(total(&mut scene), expected, "{mode}");
        }
        // 目标下面也有电，搬过去、筛着复制时都还供着。
        // The target has power below as well, so it stays powered however it got there.
        scene.run("setblock 8 -61 8 redstone_block");
        let (head, tail) = match mode.strip_prefix(" strict") {
            Some(tail) => (" strict", tail),
            None => ("", mode),
        };
        scene.run(&format!("clone 2 -60 2 2 -60 2 8 -60 8{head}{tail}"));
        for ran in 1..=3 {
            tick(&mut scene);
            assert_eq!(total(&mut scene), 2 + ran * running, "{mode}");
        }
    }
}

/// 命令方块在自己的计划刻里复制自己：正在跑的那一条也抄过去（`alreadyRunThisTick`），下一刻
/// 就跑；之后玩家再复制时那一条已经不在了。
///
/// A command block copying itself from its own scheduled tick: the tick being run is copied too
/// (`alreadyRunThisTick`) and runs the next tick; it is gone when a player copies afterwards.
#[test]
fn a_command_block_that_clones_itself_starts_the_copy() {
    let mut scene = scene();
    let (here, copy, later) = (
        BlockPos::new(2, -60, 2),
        BlockPos::new(2, -60, 6),
        BlockPos::new(2, -60, 10),
    );
    scene.run("setblock 2 -60 2 command_block{Command:\"clone 2 -60 2 2 -60 2 2 -60 6 strict\"}");
    scene.run("setblock 1 -60 2 redstone_block");
    assert_eq!(waiting(&scene.region, here).len(), 1);
    tick(&mut scene);
    let now = scene.region.tick.game_time();
    assert_eq!(last_execution(&scene.region, here), Some(now));
    assert_eq!(waiting(&scene.region, copy), [(0, TickPriority::Normal)]);
    assert!(waiting(&scene.region, here).is_empty());

    scene.run("clone 2 -60 2 2 -60 2 2 -60 10 strict");
    assert!(waiting(&scene.region, later).is_empty());

    tick(&mut scene);
    assert_eq!(last_execution(&scene.region, copy), Some(now + 1));
}

/// 数到一半的中继器：两个同一刻亮，剩下的刻数和优先级都带过去。
///
/// A repeater halfway through its delay: both light up on the same tick, with the remaining
/// ticks and the priority carried over.
#[test]
fn a_repeater_counting_down_finishes_with_its_copy() {
    let mut scene = scene();
    let (from, to) = (BlockPos::new(3, -60, 3), BlockPos::new(3, -60, 9));
    scene.run("setblock 3 -60 3 repeater[facing=west,delay=4]");
    scene.run("setblock 2 -60 3 redstone_block");
    for _ in 0..3 {
        tick(&mut scene);
    }
    let left = waiting(&scene.region, from);
    assert_eq!(left.len(), 1);
    scene.run("clone 2 -60 3 3 -60 3 2 -60 9 strict");
    assert_eq!(waiting(&scene.region, to), left);
    let lit = |scene: &Scene, pos| {
        BlockState(scene.region.chunks.block(pos).unwrap()).get(state::POWERED)
    };
    for _ in 0..left[0].0 {
        assert!(!lit(&scene, from) && !lit(&scene, to));
        tick(&mut scene);
        assert_eq!(lit(&scene, from), lit(&scene, to));
    }
    assert!(lit(&scene, from));
}

/// 官方只抄方块的计划刻，流体的不抄。
///
/// Vanilla copies block ticks only, not fluid ticks.
#[test]
fn fluid_ticks_stay_behind() {
    let mut scene = scene();
    scene.run("setblock 2 -58 2 water");
    let fluids = |scene: &Scene| {
        let mut at: Vec<_> = scene
            .region
            .block_ticks
            .pending_fluids()
            .map(|tick| tick.pos)
            .collect();
        at.sort_unstable();
        at
    };
    let before = fluids(&scene);
    assert!(!before.is_empty());
    scene.run("clone 2 -58 2 2 -58 2 8 -58 8 strict");
    assert_eq!(fluids(&scene), before);
}

/// 从下界抄到主世界：剩下的刻数不变，两边岛的时钟不一样也不变。
///
/// From the nether to the overworld: the ticks left stay the same, also when the islands' clocks
/// differ.
#[test]
fn ticks_cross_dimensions() {
    use crate::world::command_dims_tests::{region_holding, run, world_with_nether};

    for ahead in [0, 37] {
        let (mut server, client) = world_with_nether();
        let (source, target) = (BlockPos::new(2, 100, 2), BlockPos::new(11, -57, 11));
        run(
            &mut server,
            &client,
            "execute in the_nether run setblock 2 100 2 stone",
        );
        let nether = region_holding(&mut server, DimId::Nether, source.chunk());
        if ahead > 0 {
            nether.rebase_clock(ahead);
        }
        let stone = BlockState(blocks::STONE).block_id();
        nether
            .block_ticks
            .schedule(source, stone, 100, TickPriority::High);
        run(
            &mut server,
            &client,
            "clone from the_nether 2 100 2 2 100 2 to overworld 11 -57 11",
        );
        let nether = region_holding(&mut server, DimId::Nether, source.chunk());
        let left = waiting(nether, source);
        assert_eq!(left.len(), 1);
        let overworld = region_holding(&mut server, DimId::Overworld, target.chunk());
        assert_eq!(waiting(overworld, target), left, "{ahead}");
    }
}
