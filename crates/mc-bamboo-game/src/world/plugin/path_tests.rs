//! 固定工作量下分别统计玩家和容器路径的线程分配次数。
//! Count thread allocations for fixed workloads on player and container paths.
use super::super::tests::Harness;
use crate::{alloc_count::allocations, entity_sync, movement, plugin};
use mc_bamboo_blocks::{
    BlockState, HopperEntity, World, dispenser,
    entity::{Entity, EntityKind, ctx, minecart::MinecartKind},
    hopper,
    state::{FACING, FACING_HOPPER},
    world::UPDATE_ALL,
};
use mc_bamboo_core::{BlockPos, DimId, Direction, Vec3};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::item::ItemStack;
use std::hint::black_box;

const N: usize = 512;

#[test]
fn hot_path_allocations() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    let c = h.join_and_settle("Pine");
    let id = c.id;
    let island = h.world.islands.island_of_player(id).unwrap();
    let r = h.region();
    let start = r.players[&id].position();
    let near = Vec3::new(start.x + 0.125, start.y, start.z);
    let (_, motion) = allocations(|| {
        for i in 0..N {
            let dest = if i % 2 == 0 { near } else { start };
            movement::on_move_player(r, id, Some(dest), Some((i as f32, 0.0)), true, false);
            movement::on_client_tick_end(r, id);
        }
    });
    assert_eq!(r.players[&id].position(), start);
    assert_eq!(r.players[&id].yaw, 151.0);
    let up = Vec3::new(start.x, start.y + 0.42, start.z);
    let (_, jumps) = allocations(|| {
        for _ in 0..N {
            movement::on_move_player(r, id, Some(up), None, false, false);
            movement::on_client_tick_end(r, id);
            movement::on_move_player(r, id, Some(start), None, true, false);
            movement::on_client_tick_end(r, id);
        }
    });
    assert_eq!(
        r.players[&id]
            .item_use_stats
            .counter
            .get(crate::stats::Stat::custom(
                mc_bamboo_data::registries::custom_stat::JUMP
            )),
        N as i32
    );
    let (_, teleport) = allocations(|| {
        for _ in 0..N {
            assert!(!plugin::refuses_teleport(
                r,
                id,
                DimId::Overworld,
                black_box(near)
            ));
            assert!(!plugin::refuses_teleport(
                r,
                id,
                DimId::Nether,
                black_box(near)
            ));
        }
    });
    let (_, input) = allocations(|| {
        for i in 0..N {
            entity_sync::on_player_input(r, id, (i & 1) as u8);
        }
    });
    assert_eq!(r.players[&id].sync.last_input_flags, 1);
    let settings: Vec<_> = (0..N)
        .map(|i| {
            let mut options = r.players[&id].client.clone();
            if i % 2 == 0 {
                options.language = "zh_cn".into();
            }
            options
        })
        .collect();
    let (_, options) = allocations(|| {
        for next in settings {
            h.world.on_client_information(island, id, next);
        }
    });
    let r = h.region();
    let (mut level, ticks) = r.block_level();
    let mut world = World::new(&mut level, ticks);
    let funnel = BlockPos::new(4, 80, 4);
    let dropper = BlockPos::new(8, 80, 4);
    let above = BlockPos::new(12, 81, 4);
    let down = BlockState(blocks::DROPPER).with(FACING, Direction::Down);
    world.set_block(
        funnel,
        BlockState(blocks::HOPPER).with(FACING_HOPPER, Direction::Down),
        UPDATE_ALL,
    );
    world.set_block(dropper, down, UPDATE_ALL);
    for pos in [funnel.below(), funnel.above(), dropper.below(), above] {
        world.set_block(pos, BlockState(blocks::CHEST), UPDATE_ALL);
    }
    drop(world);
    use crate::{
        container::{ContainerKind, entry_in},
        region::Region,
    };
    let put = |r: &mut Region, pos, count| {
        let kind = if pos == funnel {
            ContainerKind::Hopper
        } else if pos == dropper {
            ContainerKind::Dropper
        } else {
            ContainerKind::Chest
        };
        entry_in(&mut r.containers, pos, kind).slots[0] = ItemStack::new(items::DIRT, count);
    };
    let count = |r: &Region, pos| r.containers.get(&pos).map_or(0, |v| v.slots[0].count);
    let mut hopper = HopperEntity::new(funnel);
    put(r, funnel, 1);
    let (_, push_pull) = allocations(|| {
        for _ in 0..N {
            put(r, funnel.above(), 1);
            put(r, funnel.below(), 1);
            hopper.set_cooldown(0);
            let (mut level, ticks) = r.block_level();
            let mut world = World::new(&mut level, ticks);
            hopper::push_items_tick(&mut world, funnel, &mut hopper);
            assert_eq!(hopper.cooldown_time(), 8);
        }
    });
    assert_eq!(count(r, funnel.above()), 0);
    assert_eq!(count(r, funnel), 1);
    assert_eq!(count(r, funnel.below()), 2);
    let (_, dispense) = allocations(|| {
        for _ in 0..N {
            put(r, dropper, 1);
            put(r, dropper.below(), 1);
            let (mut level, ticks) = r.block_level();
            let mut world = World::new(&mut level, ticks);
            dispenser::dispense_from(&mut world, dropper, down);
        }
    });
    assert_eq!(count(r, dropper.below()), 2);
    // 已知箱子无需再读一次全部槽位来确认存在。
    // A known chest needs no extra slot scan to establish its presence.
    let (level, _) = r.block_level();
    assert!(mc_bamboo_blocks::level::Level::known_container(
        &level,
        dropper.below()
    ));
    assert!(!mc_bamboo_blocks::level::Level::known_container(
        &level,
        dropper.above()
    ));
    let mut cart = Entity::minecart(MinecartKind::Hopper, Vec3::new(12.5, 80.0625, 4.5));
    let (_, suction) = allocations(|| {
        for _ in 0..N {
            put(r, above, 1);
            let EntityKind::Minecart(data) = &mut cart.kind else {
                unreachable!()
            };
            data.consumed_item_this_frame = false;
            data.items[0] = ItemStack::empty();
            let (mut level, ticks) = r.block_level();
            let mut world = World::new(&mut level, ticks);
            ctx::apply(ctx::Command::MinecartHopperSuck, &mut cart, &mut world);
        }
    });
    assert_eq!(count(r, above), 0);
    let EntityKind::Minecart(data) = &cart.kind else {
        unreachable!()
    };
    assert_eq!(data.items[0].count, 1);
    println!(
        "rounds={N} motion={motion} jumps={jumps} teleport_pair={teleport} input={input} options={options} hopper={push_pull} dropper={dispense} cart={suction}"
    );
}
