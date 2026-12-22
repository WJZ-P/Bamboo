//! 空箱子不留条目，但它还是个箱子：铜傀儡、比较器读到的都要和有条目时一样。铜傀儡搬东西的其他
//! 规则（大箱子、上锁的、放不下的、死掉时带着的）也在这里测。
//!
//! A chest with nothing in it has no table entry, yet it is still a chest: copper golems and
//! comparators must see it like any other. The golem's other hauling rules (double chests, locks,
//! leftovers, what it carries when it dies) are tested here too.

use mc_bamboo_blocks::{
    BlockState, World,
    entity::{Entity, EntityKind, ctx::BlockView, mob::MobType},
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

/// 铜傀儡正开着哪一格。 / Which cell the golem has open.
fn opened(region: &Region, golem: i32) -> Option<BlockPos> {
    let golem = region.entities.get(golem).expect("铜傀儡还在");
    golem.kind.mob().unwrap().copper_golem.opened_chest_pos
}

/// 朝北的大箱子（右半在东）和离它几格远的一只铜傀儡。
///
/// A double chest facing north, its right half to the east, and a golem a few blocks away.
struct Double {
    server: Harness,
    client: Client,
    right: BlockPos,
    left: BlockPos,
}

impl Double {
    fn new(threads: usize, block: u32) -> Self {
        let mut server = Harness::new(8);
        let client = server.join_and_settle("Kitten");
        let feet = BlockPos::containing(server.player(&client).position());
        let right = feet.offset(3, 0, 0);
        let left = right.west();
        for (pos, side) in [(right, ChestType::Right), (left, ChestType::Left)] {
            assert!(server.region().chunks.set_block(pos, half(block, side)));
        }
        server.set_entity_threads(threads);
        Self {
            server,
            client,
            right,
            left,
        }
    }

    fn fill(&mut self, pos: BlockPos, item: i32) {
        entry_at(self.server.region(), pos, ContainerKind::Chest)
            .slots
            .fill(ItemStack::new(item, 64));
    }

    fn tick(&mut self) {
        self.client.take_frames();
        self.server.tick();
    }

    /// 等到 `done`，最多 400 刻。 / Wait for `done`, 400 ticks at most.
    fn wait(&mut self, what: &str, done: impl Fn(&Region) -> bool) {
        for _ in 0..400 {
            if done(self.server.region()) {
                return;
            }
            self.tick();
        }
        panic!("{what}：等不到");
    }
}

/// 右半装满、左半从没放过东西：东西放进左半，一块不多一块不少。
///
/// The right half is full and the left never held anything: the stones go into the left half,
/// none lost and none doubled.
#[test]
fn a_copper_golem_uses_both_halves_of_a_double_chest() {
    for threads in DRIVERS {
        let mut scene = Double::new(threads, blocks::CHEST);
        let (right, left) = (scene.right, scene.left);
        scene.fill(right, items::STONE);
        let golem = spawn_golem(&mut scene.server, right.offset(0, 0, -4), 3);
        let what = format!("{threads} 条线程");
        scene.wait(&what, |region| stones(region, left) > 0);
        for _ in 0..200 {
            scene.tick();
        }
        let region = scene.server.region();
        assert_eq!(held(region, golem), 0, "{what}");
        assert_eq!(stones(region, left), 3, "{what}");
        assert_eq!(stones(region, right), 27 * 64, "{what}");
    }
}

/// 空手的铜傀儡从大铜箱子里拿的是右半的第一格，不管它走到哪一半跟前；手里多出来的正是箱子
/// 少掉的。
///
/// An empty-handed golem takes from the first slot of the right half whichever half it walks up
/// to, and what it holds is what the chest lost.
#[test]
fn a_copper_golem_takes_what_the_double_chest_loses() {
    for threads in DRIVERS {
        for near_right in [true, false] {
            let mut scene = Double::new(threads, blocks::COPPER_CHEST);
            let (right, left) = (scene.right, scene.left);
            scene.fill(right, items::STONE);
            scene.fill(left, items::COBBLESTONE);
            let near = if near_right { right } else { left };
            let golem = spawn_golem(&mut scene.server, near.offset(0, 0, -4), 0);
            let what = format!("{threads} 条线程，near_right = {near_right}");
            scene.wait(&what, |region| held(region, golem) > 0);
            scene.tick();
            let region = scene.server.region();
            let taken = hand(region, golem);
            assert_eq!(taken, ItemStack::new(items::STONE, 16), "{what}");
            assert_eq!(stones(region, right), 27 * 64 - 16, "{what}");
            let cobble = &region.containers.get(&left).expect("左半还有东西").slots;
            assert!(
                cobble
                    .iter()
                    .all(|stack| *stack == ItemStack::new(items::COBBLESTONE, 64)),
                "{what}"
            );
        }
    }
}

/// 大箱子是一个目标：放不进去就算两半都去过了，不会转头再开另一半；压住哪一半都打不开。
///
/// A double chest is one target: once it turned out not to take the item, neither half is tried
/// again. A block on either half keeps the golem away.
#[test]
fn a_double_chest_is_one_target() {
    for threads in DRIVERS {
        let mut scene = Double::new(threads, blocks::CHEST);
        let (right, left) = (scene.right, scene.left);
        scene.fill(right, items::COBBLESTONE);
        scene.fill(left, items::COBBLESTONE);
        let golem = spawn_golem(&mut scene.server, right.offset(0, 0, -4), 3);
        let what = format!("{threads} 条线程");
        scene.wait(&what, |region| opened(region, golem).is_some());
        let first = opened(scene.server.region(), golem);
        for _ in 0..130 {
            scene.tick();
            let now = opened(scene.server.region(), golem);
            assert!(
                now.is_none() || now == first,
                "{what}：{first:?} 之后又开了 {now:?}"
            );
        }
        assert_eq!(held(scene.server.region(), golem), 3, "{what}");

        for blocked in [right, left] {
            let mut scene = Double::new(threads, blocks::CHEST);
            let region = scene.server.region();
            assert!(region.chunks.set_block(blocked.above(), blocks::STONE));
            let golem = spawn_golem(&mut scene.server, right.offset(0, 0, -4), 3);
            for _ in 0..200 {
                scene.tick();
                let now = opened(scene.server.region(), golem);
                assert_eq!(now, None, "{what}：压住的是 {blocked:?}");
            }
        }
    }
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

/// 箱子只装得下一部分时，手里剩的拿去下一个箱子，不会守着满箱子不走。
///
/// When a chest takes only part of the stack, the rest goes on to the next chest instead of the
/// golem staying with the full one.
#[test]
fn a_copper_golem_takes_the_rest_to_another_chest() {
    for threads in DRIVERS {
        let mut server = Harness::new(8);
        let client = server.join_and_settle("Kitten");
        let feet = BlockPos::containing(server.player(&client).position());
        let full = feet.offset(3, 0, 0);
        let next = full.offset(5, 0, 0);
        let region = server.region();
        assert!(region.chunks.set_block(full, blocks::CHEST));
        assert!(region.chunks.set_block(next, blocks::CHEST));
        let slots = &mut entry_at(region, full, ContainerKind::Chest).slots;
        slots.fill(ItemStack::new(items::COBBLESTONE, 64));
        slots[4] = ItemStack::new(items::STONE, 63);
        server.set_entity_threads(threads);
        let golem = spawn_golem(&mut server, full.offset(0, 0, -4), 3);
        for _ in 0..500 {
            client.take_frames();
            server.tick();
        }
        let region = server.region();
        assert_eq!(stones(region, full), 64, "{threads} 条线程");
        assert_eq!(stones(region, next), 2, "{threads} 条线程");
        assert_eq!(held(region, golem), 0, "{threads} 条线程");
    }
}

/// 比较器读双箱按 54 格算，没放过东西的那一半也占 27 格。
///
/// A comparator reads a double chest as 54 slots; the half that never held anything is 27 of
/// them.
#[test]
fn an_untouched_half_still_counts_for_the_comparator() {
    let mut server = Harness::new(8);
    let client = server.join_and_settle("Kitten");
    let feet = BlockPos::containing(server.player(&client).position());
    let right = feet.offset(3, 0, 0);
    let left = right.west();
    let region = server.region();
    assert!(
        region
            .chunks
            .set_block(right, half(blocks::CHEST, ChestType::Right))
    );
    assert!(
        region
            .chunks
            .set_block(left, half(blocks::CHEST, ChestType::Left))
    );
    for filled in [right, left] {
        let region = server.region();
        region.containers.remove(&right);
        region.containers.remove(&left);
        entry_at(region, filled, ContainerKind::Chest)
            .slots
            .fill(ItemStack::new(items::STONE, 64));
        let (mut level, ticks) = region.block_level();
        let world = World::new(&mut level, ticks);
        let state = world.block_state(right);
        for pos in [right, left] {
            // 27 / 54 格装满：`1 + floor(0.5 * 14)`。
            assert_eq!(
                state.analog_output_signal(&world, pos, Direction::North),
                8,
                "装满 {filled:?}，读 {pos:?}"
            );
        }
    }
}

/// 地上的石头，不算铜傀儡自己掉的铜锭。 / Stones on the ground, leaving out the golem's own ingots.
fn stones_on_the_ground(region: &Region) -> Vec<ItemStack> {
    region
        .entities
        .iter()
        .filter_map(|entity| match &entity.kind {
            EntityKind::Item(ground) if ground.stack.item == items::STONE => {
                Some(ground.stack.clone())
            }
            _ => None,
        })
        .collect()
}

/// 铜傀儡带着东西死掉时的情形。 / What is special about the golem's death.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Death {
    Plain,
    AfterReload,
    WithoutMobDrops,
    CursedItem,
}

/// 从箱子里取来的东西必掉（`setGuaranteedDrop`、`dropPreservedEquipment`）：不是玩家打死的、存过
/// 盘、关了 `mob_drops`、东西带消失诅咒都一样，一块不少。
///
/// What a golem took from a chest always drops (`setGuaranteedDrop`, `dropPreservedEquipment`):
/// without a player's kill, after a reload, with `mob_drops` off and with a vanishing curse on it.
#[test]
fn a_dying_copper_golem_drops_what_it_took() {
    let mut lost = Vec::new();
    for threads in DRIVERS {
        for death in [
            Death::Plain,
            Death::AfterReload,
            Death::WithoutMobDrops,
            Death::CursedItem,
        ] {
            let dir = D6TempDir::new(&format!("golem-death-{threads}-{death:?}"));
            std::fs::create_dir_all(&dir.0).unwrap();
            mc_bamboo_storage::world_dir::WorldDir::new(&dir.0)
                .create_layout()
                .unwrap();
            let mut server = Harness::new_loaded_with_save(2, &dir.0);
            server.ensure_loaded(&[CHUNK]);
            let mut client = server.join_and_settle("Kitten");
            let curse = if death == Death::CursedItem {
                r#",components:{"minecraft:enchantments":{"minecraft:vanishing_curse":1}}"#
            } else {
                ""
            };
            command(
                &mut server,
                &format!(
                    "setblock 10 -60 10 minecraft:copper_chest{{Items:[{{Slot:0b,id:\"minecraft:stone\",count:16{curse}}}]}}"
                ),
            );
            if death == Death::WithoutMobDrops {
                command(&mut server, "gamerule minecraft:mob_drops false");
            }
            server.set_entity_threads(threads);
            let golem = spawn_golem(&mut server, CHEST.offset(0, 0, -4), 0);
            let what = format!("{death:?}，{threads} 条线程");
            for _ in 0..300 {
                client.take_frames();
                server.tick();
            }
            let taken = hand(server.region(), golem);
            assert_eq!((taken.item, taken.count), (items::STONE, 16), "{what}");
            assert_eq!(stones(server.region(), CHEST), 0, "{what}");
            if death == Death::AfterReload {
                server.shut_down();
                server = Harness::new_loaded_with_save(2, &dir.0);
                server.ensure_loaded(&[CHUNK]);
                client = server.join_and_settle("Kitten");
                server.set_entity_threads(threads);
            }
            command(&mut server, "kill @e[type=minecraft:copper_golem]");
            client.take_frames();
            server.tick();
            if stones_on_the_ground(server.region()) != [taken] {
                lost.push(what);
            }
            server.shut_down();
        }
    }
    assert!(lost.is_empty(), "没有原样掉出来：{lost:?}");
}

/// 给一格箱子上锁：要拿着绊线钩才开得了。 / Lock a chest: only a tripwire hook opens it.
fn lock(server: &mut Harness, pos: BlockPos) {
    let BlockPos { x, y, z } = pos;
    command(
        server,
        &format!("data merge block {x} {y} {z} {{lock:{{items:\"minecraft:tripwire_hook\"}}}}"),
    );
    assert!(crate::block_items::lock_tag(server.region(), pos).is_some());
}

/// 上锁的箱子不是目标（`isContainerLocked`）：拿着东西的绕过它去更远的没锁的那个，空手的不去
/// 上锁的铜箱子里拿。
///
/// A locked chest is no target (`isContainerLocked`): a golem carrying something passes it by for
/// one further away, and an empty-handed one leaves a locked copper chest alone.
#[test]
fn a_copper_golem_leaves_locked_chests_alone() {
    let mut wrong = Vec::new();
    for threads in DRIVERS {
        for block in [blocks::CHEST, blocks::TRAPPED_CHEST, blocks::COPPER_CHEST] {
            let mut server = Harness::new(8);
            let client = server.join_and_settle("Kitten");
            let feet = BlockPos::containing(server.player(&client).position());
            let locked = feet.offset(3, 0, 0);
            let open = locked.offset(5, 0, 0);
            let region = server.region();
            for pos in [locked, open] {
                assert!(region.chunks.set_block(pos, block));
            }
            let takes = block == blocks::COPPER_CHEST;
            if takes {
                for pos in [locked, open] {
                    entry_at(region, pos, ContainerKind::Chest).slots[0] =
                        ItemStack::new(items::STONE, 16);
                }
            }
            lock(&mut server, locked);
            server.set_entity_threads(threads);
            let carried = if takes { 0 } else { 3 };
            let golem = spawn_golem(&mut server, locked.offset(0, 0, -4), carried);
            for _ in 0..400 {
                client.take_frames();
                server.tick();
            }
            let region = server.region();
            let now = [
                stones(region, locked),
                stones(region, open),
                held(region, golem),
            ];
            if now != if takes { [16, 0, 16] } else { [0, 3, 0] } {
                wrong.push(format!("{block}，{threads} 条线程：{now:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// 大箱子只看走去的那一格锁没锁：锁了一半就从另一半开，里面还是那 54 格；两半都锁了才不去。
///
/// Only the cell walked to counts for a double chest: with one half locked the golem opens the
/// other one, which is still the same 54 slots. It stays away once both are locked.
#[test]
fn a_half_locked_double_chest_is_opened_from_the_other_half() {
    let mut wrong = Vec::new();
    for threads in DRIVERS {
        for (lock_right, lock_left) in [(true, false), (false, true), (true, true)] {
            let mut scene = Double::new(threads, blocks::CHEST);
            let (right, left) = (scene.right, scene.left);
            if lock_right {
                lock(&mut scene.server, right);
            }
            if lock_left {
                lock(&mut scene.server, left);
            }
            // 站在上锁的那一半跟前，不看锁就会挑它。
            // Next to the locked half, which would be the pick if locks did not count.
            let near = if lock_right { right } else { left };
            let golem = spawn_golem(&mut scene.server, near.offset(0, 0, -4), 3);
            let mut first = None;
            for _ in 0..400 {
                scene.tick();
                first = first.or(opened(scene.server.region(), golem));
            }
            let region = scene.server.region();
            let now = (first, stones(region, right), held(region, golem));
            let expected = match (lock_right, lock_left) {
                (true, true) => (None, 0, 3),
                (true, false) => (Some(left), 3, 0),
                _ => (Some(right), 3, 0),
            };
            if now != expected {
                wrong.push(format!(
                    "锁右 {lock_right}，锁左 {lock_left}，{threads} 条线程：{now:?}，应为 {expected:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
