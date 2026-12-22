//! 空箱子不留条目，但它还是个箱子：铜傀儡读到的要和有条目时一样。
//!
//! A chest with nothing in it has no table entry, yet it is still a chest: copper golems must
//! see it like any other.

use mc_bamboo_blocks::{
    BlockState,
    entity::{Entity, ctx::BlockView, mob::MobType},
    state::{CHEST_TYPE, ChestType, HORIZONTAL_FACING},
};
use mc_bamboo_core::{BlockPos, ChunkPos, Direction, Hand, Vec3};
use mc_bamboo_data::{BlockAncestor, blocks, items};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{EquipmentSlot, GameMode, PlayRequest},
};

use super::{ContainerKind, entry_at};
use crate::{
    inbound::Inbound,
    region::Region,
    world::tests::{Client, D6TempDir, Harness},
};

/// 出生点所在的区块。 / The spawn chunk.
const CHUNK: ChunkPos = ChunkPos::new(0, 0);
const CHEST: BlockPos = BlockPos::new(10, -60, 10);
/// 实体阶段的两种驱动：精确，两条线程并行。 / The two entity drivers: precise, and two workers.
const DRIVERS: [usize; 2] = [0, 2];

/// 放一只手里拿着 `count` 块石头的铜傀儡。
fn spawn_golem(server: &mut Harness, feet: BlockPos, count: i32) -> i32 {
    let mut golem = Entity::by_mob_type(
        MobType::CopperGolem,
        Vec3::new(
            f64::from(feet.x) + 0.5,
            f64::from(feet.y),
            f64::from(feet.z) + 0.5,
        ),
    );
    golem.with_mob(|_, mob| {
        mob.equipment
            .set(EquipmentSlot::MainHand, ItemStack::new(items::STONE, count));
    });
    server.spawn_entity(golem)
}

fn hand(region: &Region, golem: i32) -> ItemStack {
    let golem = region.entities.get(golem).expect("铜傀儡还在");
    let equipment = &golem.kind.mob().unwrap().equipment;
    equipment.get(EquipmentSlot::MainHand).clone()
}

fn held(region: &Region, golem: i32) -> i32 {
    hand(region, golem).count
}

fn stones(region: &Region, pos: BlockPos) -> i32 {
    region.containers.get(&pos).map_or(0, |entry| {
        entry
            .slots
            .iter()
            .filter(|stack| stack.item == items::STONE)
            .map(|stack| stack.count)
            .sum()
    })
}

fn command(server: &mut Harness, line: &str) {
    let inbox = server.inbox_sender();
    inbox
        .send(Inbound::ConsoleCommand(line.to_owned()))
        .unwrap();
    server.tick();
}

/// 空箱子是怎么来的。 / Where the empty chest comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Origin {
    Placed,
    Command,
    Loaded,
}

/// 从来没放过东西的箱子，不管怎么来的，铜傀儡都走过去把东西放进去；它也不为此常驻一份条目。
///
/// A golem walks to a chest that never held anything and fills it, wherever the chest came from.
/// The chest does not keep a table entry for that.
#[test]
fn a_copper_golem_fills_a_chest_that_never_held_anything() {
    let mut unfilled = Vec::new();
    for threads in DRIVERS {
        for origin in [Origin::Placed, Origin::Command, Origin::Loaded] {
            let dir = D6TempDir::new(&format!("empty-chest-{threads}-{origin:?}"));
            std::fs::create_dir_all(&dir.0).unwrap();
            mc_bamboo_storage::world_dir::WorldDir::new(&dir.0)
                .create_layout()
                .unwrap();
            let mut server = Harness::new_loaded_with_save(2, &dir.0);
            server.ensure_loaded(&[CHUNK]);
            let mut client = server.join_and_settle("Kitten");
            if origin == Origin::Placed {
                place_chest(&mut server, &client);
            } else {
                command(&mut server, "setblock 10 -60 10 minecraft:chest");
            }
            if origin == Origin::Loaded {
                server.shut_down();
                server = Harness::new_loaded_with_save(2, &dir.0);
                server.ensure_loaded(&[CHUNK]);
                client = server.join_and_settle("Kitten");
            }
            server.set_entity_threads(threads);
            server.tick();
            let what = format!("{origin:?}，{threads} 条线程");
            let block = server.region().chunks.block(CHEST).map(BlockState).unwrap();
            assert!(block.is(blocks::CHEST), "{what}");
            let entry = server.region().containers.get(&CHEST);
            assert!(entry.is_none(), "{what}：空箱子没有条目");

            let golem = spawn_golem(&mut server, CHEST.offset(0, 0, -4), 3);
            for _ in 0..300 {
                client.take_frames();
                server.tick();
            }
            let region = server.region();
            if (stones(region, CHEST), held(region, golem)) != (3, 0) {
                unfilled.push(what);
            }
            server.shut_down();
        }
    }
    assert!(unfilled.is_empty(), "没有放进去：{unfilled:?}");
}

fn place_chest(server: &mut Harness, client: &Client) {
    let player = server.region().players.get_mut(&client.id).unwrap();
    player.game_mode = GameMode::Creative;
    let stack = ItemStack::new(items::CHEST, 1);
    server.request(client, PlayRequest::SetCreativeModeSlot { slot: 36, stack });
    server.request(
        client,
        PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos: CHEST.below(),
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence: 1,
        },
    );
    server.tick();
}

fn half(block: u32, side: ChestType) -> u32 {
    BlockState(block)
        .with(HORIZONTAL_FACING, Direction::North)
        .with(CHEST_TYPE, side)
        .0
}

/// 没开过的战利品箱不是空箱子：官方走到跟前先生成内容再看，里面没有同种物品就不放。
///
/// An unopened loot chest is not an empty one: vanilla fills it on arrival and then looks, and
/// a golem adds nothing when it holds no matching item.
#[test]
fn a_copper_golem_adds_nothing_to_an_unopened_loot_chest() {
    for threads in DRIVERS {
        let mut server = Harness::new(8);
        let client = server.join_and_settle("Kitten");
        let feet = BlockPos::containing(server.player(&client).position());
        let chest = feet.offset(3, 0, 0);
        let region = server.region();
        assert!(region.chunks.set_block(chest, blocks::CHEST));
        entry_at(region, chest, ContainerKind::Chest).loot_table =
            Some("minecraft:chests/simple_dungeon".to_owned());
        server.set_entity_threads(threads);
        let golem = spawn_golem(&mut server, chest.offset(0, 0, -4), 3);
        let what = format!("{threads} 条线程");
        for _ in 0..300 {
            client.take_frames();
            server.tick();
        }
        let region = server.region();
        let entry = region.containers.get(&chest).expect("战利品还在");
        assert!(entry.loot_table.is_none(), "{what}：走到跟前就生成内容");
        assert!(entry.slots.iter().any(|stack| !stack.is_empty()), "{what}");
        assert_eq!(stones(region, chest), 0, "{what}");
        assert_eq!(held(region, golem), 3, "{what}");
    }
}

/// 算阶段的只读视图照实报开盖人数，岛上有没有铜傀儡都一样；猫靠它决定能不能坐上去。
///
/// The compute phase's read-only view reports opener counts whether or not a copper golem is
/// around. Cats go by it to decide where to sit.
#[test]
fn the_parallel_view_counts_openers_without_a_golem() {
    let mut server = Harness::new(8);
    let _client = server.join_and_settle("Kitten");
    let region = server.region();
    assert!(region.chunks.set_block(CHEST, blocks::CHEST));
    entry_at(region, CHEST, ContainerKind::Chest).open_count = 2;
    crate::interaction::with_entity_view(region, |view, _| {
        assert_eq!(view.container_open_count(CHEST), 2);
        assert_eq!(view.container_open_count(CHEST.above()), 0);
    });
}

/// 找箱子和逐格看方块得到同一组位置：跨区块、负坐标、上下边界、没加载的区块都对。
///
/// Looking chests up finds exactly the cells a block-by-block scan does, across chunk borders,
/// negative coordinates, the vertical limits and unloaded chunks.
#[test]
fn looking_up_chests_matches_a_scan_of_the_blocks() {
    let mut region = Region::with_keys(4, 20, false, false, crate::secure_chat::empty_keys());
    for (x, z) in [(-1, -1), (0, -1), (-1, 0), (0, 0), (1, 0), (2, 2)] {
        let column = Box::new(crate::region::RegionColumn::from_template());
        assert!(region.deliver_column(ChunkPos::new(x, z), column).is_ok());
    }
    let kinds = [
        blocks::CHEST,
        half(blocks::TRAPPED_CHEST, ChestType::Left),
        blocks::COPPER_CHEST,
        blocks::WAXED_OXIDIZED_COPPER_CHEST,
        blocks::ENDER_CHEST,
        blocks::BARREL,
        blocks::STONE,
    ];
    let mut placed = 0;
    for x in -16_i32..48 {
        for z in -16..48 {
            for y in -61..-48 {
                let mixed = (x * 7 + z * 13 + y * 5).rem_euclid(83) as usize;
                let pos = BlockPos::new(x, y, z);
                if mixed < kinds.len() && region.chunks.is_loaded(pos.chunk()) {
                    assert!(region.chunks.set_block(pos, kinds[mixed]));
                    placed += 1;
                }
            }
        }
    }
    assert!(placed > 1000);
    for (center, horizontal, vertical) in [
        (BlockPos::new(3, -55, 2), 32, 8),
        (BlockPos::new(-9, -58, -1), 32, 2),
        (BlockPos::new(15, -50, 0), 1, 1),
        (BlockPos::new(40, -55, 40), 5, 3),
    ] {
        let mut found = super::chest_positions_in(&region.chunks, center, horizontal, vertical);
        found.sort_unstable();
        let mut expected = Vec::new();
        for x in center.x - horizontal..=center.x + horizontal {
            for z in center.z - horizontal..=center.z + horizontal {
                for y in center.y - vertical..=center.y + vertical {
                    let pos = BlockPos::new(x, y, z);
                    let state = BlockState(region.chunks.block(pos).unwrap_or(blocks::VOID_AIR));
                    if region.chunks.is_loaded(pos.chunk()) && state.is_a(BlockAncestor::ChestBlock)
                    {
                        expected.push(pos);
                    }
                }
            }
        }
        expected.sort_unstable();
        assert!(!expected.is_empty(), "{center:?}");
        assert_eq!(found, expected, "{center:?}");
    }
    assert!(region.containers.is_empty(), "找一遍不会留下条目");
}
