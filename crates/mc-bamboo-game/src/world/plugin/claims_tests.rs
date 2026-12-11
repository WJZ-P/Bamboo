use mc_bamboo_blocks::{
    BlockState,
    state::{EXTENDED, FACING},
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_plugin::abi;

use super::super::tests::Harness;

/// 示例 `claims` 没有配置文件时保护主世界 X/Z 0..=15：领地里的方块不被炸，
/// 领地外的活塞推不进去，火不往领地里烧；领地外照常。
///
/// The `claims` example without a config guards overworld X/Z 0..=15: blasts spare it,
/// outside pistons cannot push in, fire stays out; outside the claim nothing changes.
#[test]
fn the_claims_example_keeps_blasts_pistons_and_fire_out() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register(
                "claims",
                std::path::Path::new("."),
                guard::claims::bamboo_plugin_v1(),
            )
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    h.ensure_loaded(&[
        ChunkPos::new(-1, -1),
        ChunkPos::new(-1, 0),
        ChunkPos::new(0, -1),
        ChunkPos::new(0, 0),
    ]);
    let region = h.region();
    let center = BlockPos::new(0, 80, 0);
    for x in -2..=2 {
        for y in -2..=2 {
            for z in -2..=2 {
                region
                    .chunks
                    .set_block(center.offset(x, y, z), blocks::DIRT);
            }
        }
    }
    // 两台朝东的活塞：一台会把石头推进领地，一台只在领地外推。
    // Two east-facing pistons: one would push stone into the claim, one stays outside.
    let base = BlockState(blocks::PISTON).with(FACING, Direction::East);
    let into = BlockPos::new(-2, 100, 5);
    let outside = BlockPos::new(-6, 100, -5);
    for piston in [into, outside] {
        region.chunks.set_block(piston, base.0);
        region
            .chunks
            .set_block(piston.below(), blocks::REDSTONE_BLOCK);
        region.chunks.set_block(piston.east(), blocks::STONE);
    }
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.explode_respawn_pillar(Vec3::new(0.5, 80.5, 0.5));
        for piston in [into, outside] {
            world.block_event(piston, base.block(), 0, 0);
        }
        world.run_block_events();
    }
    let block = |region: &mut crate::region::Region, pos| region.chunks.block(pos).unwrap();
    let mut outside_broken = 0;
    for x in -2..=2 {
        for y in -2..=2 {
            for z in -2..=2 {
                let air = block(region, center.offset(x, y, z)) == 0;
                if x >= 0 && z >= 0 {
                    assert!(!air, "claimed cell {x} {y} {z} was blown up");
                } else {
                    outside_broken += usize::from(air);
                }
            }
        }
    }
    assert!(outside_broken > 0);
    assert!(!BlockState(block(region, into)).get(EXTENDED));
    assert_eq!(block(region, into.east()), blocks::STONE);
    assert!(BlockState(block(region, outside)).get(EXTENDED));
    // 推出去的石头先变成移动中的活塞方块，方块实体阶段才落地。
    // The pushed stone is a moving piston until the block entity phase lands it.
    assert!(BlockState(block(region, outside.east().east())).is(blocks::MOVING_PISTON));

    // 火往领地里蔓延、烧领地里的方块被拒绝，领地外放行。
    // Fire into or burning inside the claim is refused; outside it is allowed.
    let fire = |pos: abi::BlockPos| abi::FireSpread {
        header: abi::EventHeader {
            size: size_of::<abi::FireSpread>() as u32,
            kind: abi::FIRE_SPREAD,
            flags: 0,
        },
        dimension: 0,
        fire: abi::BlockPos { x: -1, y: 80, z: 5 },
        pos,
        previous: 0,
        proposed: u64::from(blocks::FIRE),
    };
    let burn = |pos: abi::BlockPos| abi::BlockBurn {
        header: abi::EventHeader {
            size: size_of::<abi::BlockBurn>() as u32,
            kind: abi::BLOCK_BURN,
            flags: 0,
        },
        dimension: 0,
        fire: abi::BlockPos { x: -1, y: 80, z: 5 },
        pos,
        previous: u64::from(blocks::OAK_PLANKS),
        proposed: 0,
    };
    let inside = abi::BlockPos { x: 0, y: 81, z: 5 };
    let beside = abi::BlockPos { x: -1, y: 81, z: 5 };
    let mut verdicts = Vec::new();
    for pos in [inside, beside] {
        crate::plugin::scoped(region, |session, call, lease| unsafe {
            let mut e = fire(pos);
            session.hooks.dispatch(&mut e, call, lease);
            verdicts.push(e.header.flags & abi::CANCELLED != 0);
            let mut e = burn(pos);
            session.hooks.dispatch(&mut e, call, lease);
            verdicts.push(e.header.flags & abi::CANCELLED != 0);
        });
    }
    assert_eq!(verdicts, [true, true, false, false]);
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
