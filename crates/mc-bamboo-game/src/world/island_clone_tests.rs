//! `/clone` 的源、目标和发起人各在一个岛上，岛在两个工作线程上跑：内容、计划刻、开着的菜单和
//! 存盘标记都和整个世界一个岛时一样，搬走不多也不少。
//!
//! `/clone` with source, destination and sender each on their own island, the islands running on
//! two worker threads: contents, scheduled ticks, open menus and save marks come out as in a
//! one-island world, and a move neither duplicates nor loses anything.

use mc_bamboo_blocks::{BlockState, TickPriority};
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::packet::play::PlayRequest;

use super::{
    command_dims_tests::region_holding,
    island_crossing_tests::{first_of, make_op},
    island_split_tests::{Scene, Y, at, region_at, region_of_player, set_up, with_stack},
    tests::Harness,
};
use crate::{
    command::clone::entity_tests::{contents, leftovers},
    island::IslandDrive,
    region::Region,
};

/// 源区一排四格里放的东西。红石块在它们下面。
///
/// What the row of four source cells holds. Redstone blocks are below them.
const ROW: [&str; 4] = [
    "chest{Items:[{Slot:3b,id:\"minecraft:diamond\",count:7}]}",
    "lectern[has_book=true]{Page:1,Book:{id:\"minecraft:writable_book\",count:1,components:{\
     \"minecraft:writable_book_content\":{pages:[\"a\",\"b\"]}}}}",
    "stone",
    "repeating_command_block{Command:\"scoreboard players add #ran hits 1\"}",
];

/// 每种驱动一份三个组的世界：两个工作线程上的多岛（开头是真），和齐步的单岛。
///
/// The three-group world under each drive: several islands on two worker threads (true), and one
/// lockstep island.
fn scenes(seed: u64) -> [(bool, Scene); 2] {
    [
        (true, set_up(seed, Harness::new_islands(2, 2))),
        (
            false,
            set_up(
                seed,
                Harness::new_loaded_with_drive(2, IslandDrive::Lockstep),
            ),
        ),
    ]
}

fn text(pos: BlockPos) -> String {
    format!("{} {} {}", pos.x, pos.y, pos.z)
}

/// 第 0 组的人发一条 `/clone`，跑两刻：岛在线程上时请求可能晚一刻才执行。
///
/// Group 0 sends a `/clone` and two ticks run: with islands on threads a request may wait a tick.
fn clone(scene: &mut Scene, line: &str) {
    let client = first_of(scene, 0);
    scene
        .server
        .request(&client, PlayRequest::unsigned_command(line.to_owned()));
    scene.server.tick();
    scene.server.tick();
    assert!(!client.is_closed(), "the sender was kicked");
}

/// 控制台发一条准备用的命令：玩家连着发这么多会被当成刷屏踢掉。
///
/// The console sends a line of the setup; that many in a row would get a player kicked for spam.
fn console(scene: &mut Scene, line: String) {
    let inbox = scene.server.inbox_sender();
    inbox
        .send(crate::inbound::Inbound::ConsoleCommand(line))
        .expect("the world is there");
    scene.server.tick();
}

fn prepare(scene: &mut Scene, several: bool) {
    assert_eq!(scene.server.world.islands.several(), several);
    let sender = first_of(scene, 0);
    make_op(scene, &sender);
    console(scene, "scoreboard objectives add hits dummy".to_owned());
}

fn row(scene: &Scene, group: usize, x: i32, z: i32) -> [BlockPos; 4] {
    let center = scene.centers[group];
    [0, 1, 2, 3].map(|step| at(center, x + step, Y + 2, z))
}

/// 摆好源区。石头那格排一条很久以后才到的计划刻。
///
/// Set up the source. The stone gets a tick due far in the future.
fn furnish(scene: &mut Scene, cells: [BlockPos; 4]) {
    for (pos, block) in cells.into_iter().zip(ROW) {
        console(scene, format!("setblock {} {block}", text(pos)));
        // 后放，命令方块才收得到通知。 / Placed last, so that the command block is told.
        console(
            scene,
            format!("setblock {} redstone_block", text(pos.below())),
        );
    }
    let region = region_at(&mut scene.server.world, cells[2].chunk());
    region.block_ticks.schedule(
        cells[2],
        BlockState(blocks::STONE).block_id(),
        500,
        TickPriority::High,
    );
}

/// 这一格排着的计划刻还剩几刻。
///
/// Ticks left on what is scheduled in a cell.
fn waiting(region: &Region, pos: BlockPos) -> Vec<(i64, TickPriority)> {
    let now = region.tick.game_time();
    region
        .block_ticks
        .pending()
        .filter(|tick| tick.pos == pos)
        .map(|tick| (tick.trigger_tick - now, tick.priority))
        .collect()
}

fn entities(scene: &mut Scene) -> usize {
    let islands = scene.server.world.islands.iter();
    islands.map(|island| island.region.entities.len()).sum()
}

fn last_execution(region: &Region, pos: BlockPos) -> i64 {
    let fields = contents(region, pos).unwrap_or_default();
    fields
        .into_iter()
        .find_map(|(key, tag)| match tag {
            Tag::Long(at) if key == "LastExecution" => Some(at),
            _ => None,
        })
        .unwrap_or(i64::MIN)
}

/// 从一个岛抄、搬到另一个岛，发起人在第三个岛。目标上原来开着的箱子和源上开着的箱子都关掉。
///
/// Copying and moving from one island to another, sent from a third. The chest open at the
/// destination and the one open at the source both close.
#[test]
fn a_clone_between_islands_carries_everything_once() {
    with_stack(|| {
        for moving in [false, true] {
            for (several, mut scene) in scenes(12) {
                let what = format!("move {moving}, islands {several}");
                prepare(&mut scene, several);
                let (from, to) = (row(&scene, 1, 2, 4), row(&scene, 2, 14, 4));
                // 目标跨着两个区块。 / The destination spans two chunks.
                assert_ne!(to[0].chunk(), to[3].chunk());
                furnish(&mut scene, from);
                for pos in to {
                    let below = text(pos.below());
                    console(&mut scene, format!("setblock {below} redstone_block"));
                }
                let old = "chest{Items:[{Slot:0b,id:\"minecraft:dirt\",count:64}]}";
                console(&mut scene, format!("setblock {} {old}", text(to[0])));

                let viewers = [first_of(&scene, 1), first_of(&scene, 2)];
                for (viewer, chest) in viewers.iter().zip([from[0], to[0]]) {
                    let above = Vec3::new(
                        f64::from(chest.x) + 0.5,
                        f64::from(chest.y) + 1.0,
                        f64::from(chest.z) + 2.5,
                    );
                    let region = region_of_player(&mut scene.server.world, viewer.id);
                    crate::player_move::place_player(region, viewer.id, above);
                    assert!(crate::menu::open_block(region, viewer.id, chest), "{what}");
                }
                let world = &mut scene.server.world;
                let source = region_at(world, from[0].chunk());
                let before: Vec<_> = from[..3].iter().map(|&pos| contents(source, pos)).collect();
                assert_eq!(waiting(source, from[2]).len(), 1, "{what}");
                assert_eq!(entities(&mut scene), 0, "{what}");
                // 前面改过的都算存好了。 / Count everything changed so far as saved.
                let chunks = [from[0].chunk(), to[0].chunk(), to[3].chunk()];
                let saved = chunks.map(|chunk| {
                    let world = &mut scene.server.world;
                    let island = world.islands.island_of_chunk(chunk).unwrap();
                    let island = world.islands.get_mut(island).unwrap();
                    island.drain_save_changes();
                    island.region.snapshot_content(chunk)
                });

                let mode = if moving { " replace move" } else { "" };
                let (first, last, target) = (text(from[0]), text(from[3]), text(to[0]));
                clone(&mut scene, &format!("clone {first} {last} {target}{mode}"));

                assert_eq!(scene.server.world.islands.several(), several, "{what}");
                assert_eq!(entities(&mut scene), 0, "{what}: nothing drops");
                let world = &mut scene.server.world;
                let there = region_at(world, to[0].chunk());
                let copied: Vec<_> = to[..3].iter().map(|&pos| contents(there, pos)).collect();
                assert_eq!(copied, before, "{what}");
                let copied_tick = waiting(there, to[2]);
                let source = region_at(world, from[0].chunk());
                assert_eq!(waiting(source, from[2]), copied_tick, "{what}");
                assert_eq!(copied_tick.len(), 1, "{what}");
                if moving {
                    for pos in from {
                        assert_eq!(source.chunks.block(pos), Some(blocks::AIR), "{what}");
                        assert_eq!(leftovers(source, pos), [""; 0], "{what}");
                    }
                } else {
                    let kept: Vec<_> = from[..3].iter().map(|&pos| contents(source, pos)).collect();
                    assert_eq!(kept, before, "{what}");
                }
                for (viewer, chest, closed) in
                    [(&viewers[0], from[0], moving), (&viewers[1], to[0], true)]
                {
                    let region = region_of_player(world, viewer.id);
                    assert_eq!(!region.menus.contains_key(&viewer.id), closed, "{what}");
                    let openers = crate::container::open_count(&region.containers, chest);
                    assert_eq!(openers, i32::from(!closed), "{what}");
                }
                for (chunk, saved) in chunks.into_iter().zip(saved) {
                    let now = region_at(world, chunk).unload_content(chunk);
                    assert_ne!(now, saved, "{what}: {chunk:?} has to be saved");
                }

                // 复制过去的循环命令方块接着跑，搬走的那格不再跑。
                // The copied repeating command block keeps running; a moved one's old cell stops.
                for _ in 0..3 {
                    scene.server.tick();
                }
                let world = &mut scene.server.world;
                let there = region_at(world, to[3].chunk());
                let now = there.tick.game_time();
                assert!(now - last_execution(there, to[3]) <= 1, "{what}");
                let source = region_at(world, from[3].chunk());
                assert_eq!(
                    !source.command_blocks.contains_key(&from[3]),
                    moving,
                    "{what}"
                );
                scene.server.world.assert_island_invariants();
            }
        }
    });
}

/// 源区横跨两个岛（中间没加载）或者目标伸进没加载的区块：什么都不动，不会只抄一半。
///
/// A source reaching across two islands with unloaded chunks between, or a destination sticking
/// out into unloaded ones: nothing changes, no half copy.
#[test]
fn a_clone_through_unloaded_chunks_changes_nothing() {
    with_stack(|| {
        for (several, mut scene) in scenes(12) {
            prepare(&mut scene, several);
            let (from, to) = (row(&scene, 1, 2, 4), row(&scene, 2, 2, 4));
            furnish(&mut scene, from);
            let region = region_at(&mut scene.server.world, from[0].chunk());
            let before = from.map(|pos| region.chunks.block(pos));
            console(
                &mut scene,
                "gamerule max_block_modifications 10000000".to_owned(),
            );
            let edge = |scene: &mut Scene| {
                let world = &mut scene.server.world;
                let start = to[0].chunk();
                let mut x = start.x;
                while world
                    .islands
                    .island_of_chunk(ChunkPos::new(x + 1, start.z))
                    .is_some()
                {
                    x += 1;
                }
                BlockPos::new(x * 16 + 14, to[0].y, to[0].z)
            };
            let edge = edge(&mut scene);
            // 目标一直贴到加载着的边上就行。 / Right up to the loaded edge it works.
            let inside = edge.offset(-2, 0, 2);
            clone(
                &mut scene,
                &format!("clone {} {} {}", text(from[0]), text(from[3]), text(inside)),
            );
            let region = region_at(&mut scene.server.world, inside.chunk());
            assert_eq!(region.chunks.block(inside), before[0], "islands {several}");
            let lines = [
                format!(
                    "clone {} {} {} replace move",
                    text(from[0]),
                    text(to[0]),
                    text(at(scene.centers[0], 1, Y + 9, 1))
                ),
                format!(
                    "clone {} {} {} replace move",
                    text(from[0]),
                    text(from[3]),
                    text(edge)
                ),
            ];
            for line in lines {
                clone(&mut scene, &line);
                let region = region_at(&mut scene.server.world, from[0].chunk());
                assert_eq!(from.map(|pos| region.chunks.block(pos)), before, "{line}");
                assert!(region.containers.contains_key(&from[0]), "{line}");
                let region = region_at(&mut scene.server.world, edge.chunk());
                assert_eq!(region.chunks.block(edge), Some(blocks::AIR), "{line}");
            }
        }
    });
}

/// 从主世界的另一个岛搬到下界再搬回第三个岛。
///
/// From another overworld island to the nether and back to a third island.
#[test]
fn a_move_through_the_nether_returns_whole() {
    with_stack(|| {
        for (several, mut scene) in scenes(12) {
            prepare(&mut scene, several);
            let nether = ChunkPos::new(0, 0);
            let world = &mut scene.server.world;
            world.force_chunk_in(DimId::Nether, nether, true);
            for _ in 0..64 {
                scene.server.tick();
            }
            let (from, to) = (row(&scene, 1, 2, 4), row(&scene, 2, 14, 4));
            furnish(&mut scene, from);
            let region = region_at(&mut scene.server.world, from[0].chunk());
            let before: Vec<_> = from[..3].iter().map(|&pos| contents(region, pos)).collect();
            let below = BlockPos::new(3, 90, 3);
            clone(
                &mut scene,
                &format!(
                    "clone from overworld {} {} to the_nether {} replace move",
                    text(from[0]),
                    text(from[3]),
                    text(below)
                ),
            );
            let region = region_at(&mut scene.server.world, from[0].chunk());
            for pos in from {
                assert_eq!(leftovers(region, pos), [""; 0], "islands {several}");
            }
            let region = region_holding(&mut scene.server, DimId::Nether, nether);
            let there: Vec<_> = (0..3)
                .map(|x| contents(region, below.offset(x, 0, 0)))
                .collect();
            assert_eq!(there, before, "islands {several}");
            clone(
                &mut scene,
                &format!(
                    "clone from the_nether {} {} to overworld {} replace move",
                    text(below),
                    text(below.offset(3, 0, 0)),
                    text(to[0])
                ),
            );
            let region = region_holding(&mut scene.server, DimId::Nether, nether);
            for x in 0..4 {
                assert_eq!(leftovers(region, below.offset(x, 0, 0)), [""; 0]);
            }
            let region = region_at(&mut scene.server.world, to[0].chunk());
            let back: Vec<_> = to[..3].iter().map(|&pos| contents(region, pos)).collect();
            assert_eq!(back, before, "islands {several}");
            // 500 刻的那条两次都跟着走。 / The 500-tick entry followed both times.
            assert_eq!(waiting(region, to[2]).len(), 1, "islands {several}");
            assert_eq!(entities(&mut scene), 0, "islands {several}");
        }
    });
}
