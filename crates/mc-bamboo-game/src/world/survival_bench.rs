//! 单岛生存机器固定负载。用真实的世界刻，输入代替建造者、自然刷怪和等待作物长高。
//! Single-island survival builds on real world ticks. Fixed inputs stand in
//! for builders, natural spawning and waiting for crop growth.

use std::time::Instant;

use mc_bamboo_blocks::{
    BlockState, HopperEntity, LevelRandom, TickPriority,
    behaviour::machines::FurnaceEntity,
    entity::{Entity, EntityKind, KindPublic, minecart::MinecartKind, mob::MobType},
    state::{BED_PART, BedPart, EXTENDED, FACING, FACING_HOPPER, HORIZONTAL_FACING, POWERED},
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Vec3};
use mc_bamboo_data::{CookingKind, blocks, items, registries::entity_type};
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

use super::{DirectorMode, World, WorldConfig, entity_phase_bench::process_counters};
use crate::{
    alloc_count,
    bench::{BenchContainer, BenchWorld},
    server_properties::ServerProperties,
};

const SEED: i64 = 0x5eed;
const TYPES: [i32; 10] = [
    items::APPLE,
    items::BREAD,
    items::BONE,
    items::ARROW,
    items::STRING,
    items::ROTTEN_FLESH,
    items::IRON_INGOT,
    items::POPPY,
    items::SAND,
    items::SUGAR_CANE,
];

fn chest(world: &mut BenchWorld<'_>, pos: BlockPos) {
    world.set_block(pos, blocks::CHEST);
    world.set_container(pos, BenchContainer::Chest, vec![ItemStack::empty(); 27]);
}

fn hopper(world: &mut BenchWorld<'_>, pos: BlockPos, facing: Direction, slots: Vec<ItemStack>) {
    world.set_block(
        pos,
        BlockState(blocks::HOPPER).with(FACING_HOPPER, facing).0,
    );
    world.set_container(pos, BenchContainer::Hopper, slots);
    world.insert_block_entity(Box::new(HopperEntity::new(pos)));
}

fn sorter(world: &mut BenchWorld<'_>) {
    // 十路并排。上层向东送，下层每种物品一格，四格填充，定时解锁下料。
    // Ten eastbound lines. Each filter below has one matching slot and
    // four filler slots. A periodic unlock drains it into the chest.
    for lane in 0..10 {
        let z = 2 + lane * 3;
        for (index, &item) in TYPES.iter().enumerate() {
            let pos = BlockPos::new(2 + index as i32, 65, z);
            chest(world, pos.below());
            let mut slots = vec![ItemStack::new(items::DIRT, 1); 5];
            slots[0] = ItemStack::new(item, 41);
            hopper(world, pos, Direction::Down, slots);
            hopper(
                world,
                pos.above(),
                Direction::East,
                vec![ItemStack::empty(); 5],
            );
            world.set_block_and_update(pos.offset(0, 0, 1), blocks::REDSTONE_BLOCK);
        }
        let feed = BlockPos::new(2, 67, z);
        chest(world, feed);
        let supply = (0..27)
            .map(|i| ItemStack::new(TYPES[(i + lane as usize) % 10], 4))
            .collect();
        world.set_container(feed, BenchContainer::Chest, supply);
        chest(world, BlockPos::new(12, 66, z));
    }
}

fn villagers(world: &mut BenchWorld<'_>) {
    for i in 0..100 {
        let x = 24 + i % 10 * 3;
        let z = 2 + i / 10 * 3;
        for y in [64, 65] {
            for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                world.set_block(BlockPos::new(x + dx, y, z + dz), blocks::GLASS);
            }
        }
        world.set_block(BlockPos::new(x, 64, z - 1), blocks::COMPOSTER);
        world.console_command(&format!("summon villager {x}.5 64 {z}.5"));
    }
    // 刷铁机的惊吓室和收集层。僵尸留在屋顶下，傀儡与村民分层。
    // Panic chamber and collection floor. Shade the zombie and separate
    // the golem from the villagers vertically.
    for x in 24..35 {
        for z in 38..49 {
            for y in 64..67 {
                if x == 24 || x == 34 || z == 38 || z == 48 || x == 30 {
                    world.set_block(BlockPos::new(x, y, z), blocks::STONE);
                }
            }
            world.set_block(BlockPos::new(x, 67, z), blocks::STONE);
            if x == 24 || x == 34 || z == 38 || z == 48 {
                world.set_block(BlockPos::new(x, 68, z), blocks::STONE);
                world.set_block(BlockPos::new(x, 69, z), blocks::STONE);
            }
        }
    }
    for z in [40, 43, 46] {
        for (x, part) in [(25, BedPart::Foot), (26, BedPart::Head)] {
            world.set_block(
                BlockPos::new(x, 64, z),
                BlockState(blocks::WHITE_BED)
                    .with(HORIZONTAL_FACING, Direction::East)
                    .with(BED_PART, part)
                    .0,
            );
        }
        world.console_command(&format!("summon villager 28.5 64 {z}.5"));
    }
    world.set_block(BlockPos::new(30, 65, 43), blocks::AIR);
    world.console_command("summon zombie 32.5 64 43.5");
    world.console_command("summon iron_golem 27.5 68 42.5");
    let collector = BlockPos::new(32, 67, 46);
    chest(world, collector.below());
    hopper(
        world,
        collector,
        Direction::Down,
        vec![ItemStack::empty(); 5],
    );
}

fn machinery(world: &mut BenchWorld<'_>) {
    for i in 0..16 {
        let x = 2 + i % 4 * 5;
        let z = 36 + i / 4 * 5;
        let pair = BlockPos::new(x, 64, z);
        for (dx, dir) in [(0, Direction::East), (1, Direction::West)] {
            world.set_block(
                pair.offset(dx, 0, 0),
                BlockState(blocks::OBSERVER).with(FACING, dir).0,
            );
        }
        world.set_block(pair.offset(-1, 0, 0), blocks::REDSTONE_LAMP);
        world.schedule_tick(
            pair,
            BlockState(blocks::OBSERVER).block_id(),
            2,
            TickPriority::Normal,
        );
        for dy in [0, 1] {
            world.set_block(
                pair.offset(0, dy, 2),
                BlockState(blocks::STICKY_PISTON)
                    .with(FACING, Direction::East)
                    .0,
            );
            world.set_block(pair.offset(1, dy, 2), blocks::STONE);
        }
        let tower = BlockPos::new(43 + i % 4, 64, 39 + i / 4);
        chest(world, tower.below());
        hopper(world, tower, Direction::Down, vec![ItemStack::empty(); 5]);
        let root = BlockPos::new(2 + i * 3, 64, 56);
        world.set_block(root.below(), blocks::SAND);
        world.set_block(root.offset(0, -1, -1), blocks::WATER);
        world.set_block(root, blocks::SUGAR_CANE);
        world.set_block(
            root.offset(0, 1, 1),
            BlockState(blocks::PISTON).with(FACING, Direction::North).0,
        );
        world.set_block(
            root.offset(0, 2, 1),
            BlockState(blocks::OBSERVER)
                .with(FACING, Direction::North)
                .0,
        );
        world.set_block(root.offset(0, 1, 2), blocks::STONE);
        world.set_block_and_update(root.offset(0, 2, 2), blocks::REDSTONE_WIRE);
    }
    for x in 42..=47 {
        for z in 38..=43 {
            if x == 42 || x == 47 || z == 38 || z == 43 {
                for y in 65..=87 {
                    world.set_block(BlockPos::new(x, y, z), blocks::STONE);
                }
            }
        }
    }
}

fn drive_sorter(world: &mut BenchWorld<'_>, t: i32) {
    for lane in 0..10 {
        let x = 2 + (t / 3) % 10;
        let pos = BlockPos::new(x, 65, 3 + lane * 3);
        match t % 3 {
            0 => world.set_block_and_update(pos, blocks::AIR),
            1 => world.set_block_and_update(pos, blocks::REDSTONE_BLOCK),
            _ => {}
        }
    }
}

fn drive(world: &mut BenchWorld<'_>, t: i32) {
    drive_sorter(world, t);
    if t % 32 == 0 {
        world.spawn_item(
            Vec3::new(32.5, 68.25, 46.5),
            ItemStack::new(items::IRON_INGOT, 4),
        );
    }
    for i in 0..16 {
        if t % 8 == 0 {
            let x = 43.5 + f64::from(i % 4);
            let z = 39.5 + f64::from(i / 4);
            for _ in 0..6 {
                world.spawn_item(
                    Vec3::new(x, 86.0, z),
                    ItemStack::new(items::ROTTEN_FLESH, 1),
                );
            }
        }
        if t % 10 == 0 {
            let power = if t % 20 == 0 {
                blocks::REDSTONE_BLOCK
            } else {
                blocks::AIR
            };
            for y in [64, 65] {
                world.set_block_and_update(BlockPos::new(1 + i % 4 * 5, y, 38 + i / 4 * 5), power);
            }
        }
        if t % 40 == i * 2 {
            for y in [65, 66] {
                world.set_block_and_update(BlockPos::new(2 + i * 3, y, 56), blocks::SUGAR_CANE);
            }
        }
    }
}

fn single_island() -> (crate::InboundSender, World) {
    let (inbox, rx) = crate::inbound_channel();
    let mut game = World::new(
        WorldConfig {
            properties: ServerProperties {
                pause_when_empty_seconds: 0,
                ..Default::default()
            },
            islands: false,
            island_threads: 0,
            chunk_worker_threads: 0,
            director_mode: DirectorMode::Tick,
            ..Default::default()
        },
        rx,
    );
    let chunks: Vec<_> = (0..4)
        .flat_map(|x| (0..4).map(move |z| ChunkPos::new(x, z)))
        .collect();
    BenchWorld::new(&mut game).force_chunks(&chunks);
    for _ in 0..1000 {
        if BenchWorld::new(&mut game).all_loaded(&chunks) {
            break;
        }
        game.tick_unpaced();
    }
    let region = &mut game.islands.region;
    region.random = LevelRandom::new(SEED);
    region.sound_seed_generator = LevelRandom::new(SEED);
    region.entities.set_entity_seeds(SEED);
    assert!(BenchWorld::new(&mut game).all_loaded(&chunks));
    (inbox, game)
}

#[test]
#[ignore = "单岛六种生存机器固定负载 / single-island survival builds"]
fn survival_machines() {
    let (_inbox, mut game) = single_island();
    let mut world = BenchWorld::new(&mut game);
    for x in 0..56 {
        for z in 0..60 {
            world.set_block(BlockPos::new(x, 63, z), blocks::STONE);
        }
    }
    sorter(&mut world);
    villagers(&mut world);
    machinery(&mut world);
    let mut clock = false;
    let mut door = false;
    let mut harvest = false;
    for t in 0..200 {
        drive(&mut BenchWorld::new(&mut game), t);
        game.tick_unpaced();
        let world = BenchWorld::new(&mut game);
        clock |= BlockState(world.block_state(BlockPos::new(2, 64, 36))).get(POWERED);
        door |= BlockState(world.block_state(BlockPos::new(2, 64, 38)))
            .try_get(EXTENDED)
            .unwrap_or(false);
        harvest |= BlockState(world.block_state(BlockPos::new(2, 65, 57)))
            .try_get(EXTENDED)
            .unwrap_or(false);
    }
    let region = &game.islands.region;
    for (kind, count) in [
        (entity_type::VILLAGER, 103),
        (entity_type::ZOMBIE, 1),
        (entity_type::IRON_GOLEM, 1),
    ] {
        assert_eq!(
            region.entities.uids_of_type(kind).count(),
            count,
            "kind={kind}"
        );
    }
    assert!(
        clock && door && harvest,
        "clock={clock} door={door} harvest={harvest}"
    );
    assert!(region.entities.uids_of_type(entity_type::ITEM).any(|uid| {
        matches!(
            region.entities.public_at(uid).map(|e| &e.kind),
            Some(KindPublic::Item { stack, .. })
                if stack.item == items::ROTTEN_FLESH && stack.count > 1
        )
    }));
    eprintln!("survival ready");
    let before = process_counters();
    let start = Instant::now();
    let ((), alloc) = alloc_count::allocations(|| {
        for t in 200..800 {
            drive(&mut BenchWorld::new(&mut game), t);
            game.tick_unpaced();
        }
    });
    let us = start.elapsed().as_micros();
    let ins = before.zip(process_counters()).map(|(a, b)| b.0 - a.0);
    let region = &game.islands.region;
    let collected = |pos| {
        region
            .containers
            .get(&pos)
            .unwrap()
            .slots
            .iter()
            .map(|s| s.count)
            .sum::<i32>()
    };
    let sorted = collected(BlockPos::new(2, 64, 2));
    let tower = collected(BlockPos::new(43, 63, 39));
    let iron = collected(BlockPos::new(32, 66, 46));
    eprintln!(
        "survival ticks=600 ins={ins:?} alloc={alloc} us={us} sorted={sorted} tower={tower} iron={iron} entities={} rng={}",
        region.entities.len(),
        region.random.source().seed()
    );
    assert!(sorted > 0 && tower > 0 && iron > 0);
    // 复制附近每个村民的公开状态会使本场景超过两千万次分配。
    // Copying every nearby villager's public state takes over 20 million allocations.
    if !cfg!(debug_assertions) {
        assert!(alloc < 3_000_000, "{alloc} allocations in 600 ticks");
    }
}

fn warehouse(world: &mut BenchWorld<'_>) {
    for x in 0..64 {
        for z in 0..64 {
            world.set_block(BlockPos::new(x, 63, z), blocks::STONE);
            world.set_block(BlockPos::new(x, 76, z), blocks::STONE);
        }
    }
    sorter(world);
    for row in 0..25 {
        for col in 0..20 {
            let pos = BlockPos::new(16 + 2 * col, 64, 2 + 2 * row);
            world.set_block(pos, blocks::CHEST);
            let stack = ItemStack::new(TYPES[col as usize % TYPES.len()], 32);
            world.set_container(pos, BenchContainer::Chest, vec![stack; 27]);
        }
        world.set_block(
            BlockPos::new(15, 64, 2 + 2 * row),
            BlockState(blocks::COMPARATOR)
                .with(HORIZONTAL_FACING, Direction::East)
                .0,
        );
        world.set_block(BlockPos::new(14, 64, 2 + 2 * row), blocks::REDSTONE_LAMP);
    }
    for i in 0..64 {
        let pos = furnace_pos(i);
        chest(world, pos.offset(0, -2, 0));
        for feed in [pos.below(), pos.above()] {
            hopper(world, feed, Direction::Down, vec![ItemStack::empty(); 5]);
        }
        let feed = pos.offset(0, 2, 0);
        chest(world, feed);
        world.set_container(
            feed,
            BenchContainer::Chest,
            vec![ItemStack::new(items::RAW_IRON, 64); 27],
        );
        world.set_block(pos, blocks::FURNACE);
        let mut furnace = FurnaceEntity::new(pos, CookingKind::Smelting);
        furnace.set_item(1, ItemStack::new(items::COAL, 8));
        world.insert_block_entity(Box::new(furnace));
    }
    for x in 2..52 {
        for z in [54, 56, 58, 60] {
            for y in 64..74 {
                world.set_block(BlockPos::new(x, y, z - 1), blocks::STONE);
            }
        }
    }
    for i in 0..200 {
        let (x, y) = track(i);
        for z in 2..62 {
            world.set_block(BlockPos::new(x, y - 1, z), blocks::REDSTONE_BLOCK);
            world.set_block(
                BlockPos::new(x, y, z),
                BlockState(blocks::POWERED_RAIL).with(POWERED, true).0,
            );
        }
        for z in [1, 62] {
            world.set_block(BlockPos::new(x, y, z), blocks::STONE);
        }
    }
}

fn furnace_pos(i: i32) -> BlockPos {
    BlockPos::new(1 + 2 * (i % 8), 66, 34 + 2 * (i / 8))
}

fn track(i: i32) -> (i32, i32) {
    (2 + (i % 40), 81 + 3 * (i / 40))
}

fn pile(i: i32, item: i32, count: i32, age: i32) -> Entity {
    let pos = Vec3::new(
        0.5 + f64::from(i % 32) * 2.0,
        77.0,
        0.5 + f64::from(i / 32) * 2.0,
    );
    let mut entity =
        Entity::ground_item_with_delta(pos, ItemStack::new(item, count), Vec3::default());
    let EntityKind::Item(ground) = &mut entity.kind else {
        unreachable!()
    };
    ground.age = age;
    entity
}

fn decorate(game: &mut World) {
    let entities = &mut game.islands.region.entities;
    for x in 2..52 {
        for z in [54, 56, 58, 60] {
            for y in 64..74 {
                let mut e = Entity::item_frame(BlockPos::new(x, y, z), Direction::South, false);
                let EntityKind::ItemFrame(frame) = &mut e.kind else {
                    unreachable!()
                };
                frame.item = ItemStack::new(TYPES[(y - 64) as usize], 1);
                entities.spawn(e);
            }
        }
    }
    for i in 0..500 {
        let pos = Vec3::new(
            18.5 + f64::from(i % 20) * 2.0,
            64.0,
            1.5 + f64::from(i / 20) * 2.0,
        );
        let mut e = Entity::by_mob_type(MobType::ArmorStand, pos);
        if i % 2 == 0 {
            e.set_custom_name(Some(mc_bamboo_nbt::Tag::String(format!("Stand {i}"))));
            e.kind
                .mob_mut()
                .unwrap()
                .equipment
                .set(EquipmentSlot::Head, ItemStack::new(items::IRON_HELMET, 1));
        }
        entities.spawn(e);
    }
    for i in 0..200 {
        let (x, y) = track(i);
        let kind = [
            MinecartKind::Rideable,
            MinecartKind::Chest,
            MinecartKind::Hopper,
        ][i as usize % 3];
        let mut e = Entity::minecart(
            kind,
            Vec3::new(
                f64::from(x) + 0.5,
                f64::from(y) + 0.0625,
                3.5 + f64::from(i % 56),
            ),
        );
        e.delta.z = 0.3;
        entities.spawn(e);
    }
    for i in 0..1024 {
        entities.spawn(pile(i, items::COBBLESTONE, 2, 5999 - i));
    }
}

fn restock(game: &mut World, t: i32) {
    let mut world = BenchWorld::new(game);
    drive_sorter(&mut world, t);
    if t % 8 == 0 {
        for row in 0..25 {
            let pos = BlockPos::new(16, 64, 2 + 2 * row);
            let stack = if t % 16 == 0 {
                ItemStack::empty()
            } else {
                ItemStack::new(items::APPLE, 64)
            };
            BenchWorld::new(game).set_container(pos, BenchContainer::Chest, vec![stack; 27]);
            // 用同一次容器通知驱动比较器，包括清空的半周期。
            // Notify the comparator on both edges of the inventory change.
            let region = &mut game.islands.region;
            let (mut level, ticks) = region.block_level();
            mc_bamboo_blocks::World::new(&mut level, ticks)
                .update_neighbour_for_output_signal(pos, BlockState(blocks::CHEST).block());
        }
    }
    for _ in 0..2 {
        game.islands
            .region
            .entities
            .spawn(pile(t, items::STONE, 1, 4976));
    }
}

fn check_warehouse(game: &World, t: i32) -> (i32, i32) {
    let region = &game.islands.region;
    let entities = &region.entities;
    for (kind, n) in [
        (entity_type::ITEM_FRAME, 2000),
        (entity_type::ARMOR_STAND, 500),
        (entity_type::MINECART, 67),
        (entity_type::CHEST_MINECART, 67),
        (entity_type::HOPPER_MINECART, 66),
    ] {
        assert_eq!(entities.uids_of_type(kind).count(), n, "kind={kind}");
    }
    let mut old = 0;
    let mut merged = 0;
    let mut fresh = 0;
    for uid in entities.uids_of_type(entity_type::ITEM) {
        if let KindPublic::Item { stack, .. } = &entities.public_at(uid).unwrap().kind {
            if stack.item == items::COBBLESTONE {
                old += 1;
            }
            if stack.item == items::STONE {
                fresh += stack.count;
                merged += i32::from(stack.count == 2);
            }
        }
    }
    assert_eq!(old, 1024 - t);
    assert_eq!(fresh, 2 * t);
    assert!(merged > t / 2, "merged={merged}");
    if t == 200 {
        return (0, merged);
    }
    let mut cooked = 0;
    for i in 0..64 {
        let stack = &region.containers[&furnace_pos(i).offset(0, -2, 0)].slots[0];
        assert_eq!(stack.item, items::IRON_INGOT, "furnace {i}");
        cooked += stack.count;
    }
    (cooked, merged)
}

#[test]
#[ignore = "单岛装饰和仓储固定负载 / single-island decoration and storage"]
fn decoration_storage() {
    let (_inbox, mut game) = single_island();
    warehouse(&mut BenchWorld::new(&mut game));
    decorate(&mut game);
    let mut lit = false;
    let mut off = false;
    for t in 0..200 {
        restock(&mut game, t);
        game.tick_unpaced();
        let powered = BlockState(BenchWorld::new(&mut game).block_state(BlockPos::new(15, 64, 2)))
            .get(POWERED);
        lit |= powered;
        off |= lit && !powered;
    }
    assert!(lit && off);
    check_warehouse(&game, 200);
    let carts = |game: &World| {
        let entities = &game.islands.region.entities;
        [
            entity_type::MINECART,
            entity_type::CHEST_MINECART,
            entity_type::HOPPER_MINECART,
        ]
        .into_iter()
        .flat_map(|kind| entities.uids_of_type(kind))
        .map(|uid| (uid, entities.public_at(uid).unwrap().position.z))
        .collect::<Vec<_>>()
    };
    let positions = carts(&game);
    eprintln!("storage ready");
    let before = process_counters();
    let start = Instant::now();
    let ((), alloc) = alloc_count::allocations(|| {
        for t in 200..800 {
            restock(&mut game, t);
            game.tick_unpaced();
        }
    });
    let us = start.elapsed().as_micros();
    let ins = before.zip(process_counters()).map(|(a, b)| b.0 - a.0);
    let (cooked, merged) = check_warehouse(&game, 800);
    let moved = positions
        .into_iter()
        .filter(|&(uid, z)| {
            game.islands
                .region
                .entities
                .public_at(uid)
                .unwrap()
                .position
                .z
                != z
        })
        .count();
    let region = &game.islands.region;
    let sorted = region.containers[&BlockPos::new(2, 64, 2)].slots[0].count;
    eprintln!(
        "storage ticks=600 ins={ins:?} alloc={alloc} us={us} cooked={cooked} merged={merged} moved={moved} sorted={sorted} entities={} rng={}",
        region.entities.len(),
        region.random.source().seed()
    );
    assert_eq!(moved, 200);
    assert!(sorted > 0);
}
