//! 卸载、停服时没改过的区块不写盘，改过的一个都不能漏。
//!
//! 主要靠随机操作：放方块、改容器、长植物、排计划刻、实体进出、邻居的光、红石、岛拆合、写盘失败
//! 再恢复、`/save-off`，中间随机穿插卸载、重新加载、停服重开。每次收回的盒子都另外完整编一份，也就是
//! 「每次都写」的老做法会写下的内容，停服以后逐个和盘上比。改坏确认见 [`every_kind_of_mark_matters`]。
//!
//! Unloads and shutdown skip unchanged chunks and must never miss a changed one. Random edits of
//! every kind run between random unloads, reloads and restarts; each reclaimed box is also
//! encoded whole, which is what always writing would have left on disk, and compared with the
//! disk after the shutdown.

use mc_bamboo_blocks::ticks::TickPriority;
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::blocks;
use mc_bamboo_world::director::TicketOp;

use super::tests::{D6TempDir, Harness};
use crate::{
    director_host::UnloadCounters,
    inbound::{Inbound, PlayerId},
    region::{Region, content_id::miss, disk_check},
    save_session::SaveCommand,
};

struct Rng(u64);

impl Rng {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) % limit
    }

    fn pick<T: Copy>(&mut self, from: &[T]) -> T {
        from[self.below(from.len() as u64) as usize]
    }
}

/// 两片区块，中间那几个加载时连成一个岛，卸载后又分开。
/// Two patches; the chunks between them join the islands when loaded.
const CHUNKS: [(i32, i32); 9] = [
    (0, 0),
    (1, 0),
    (0, 1),
    (8, 0),
    (9, 0),
    (9, 1),
    (3, 0),
    (5, 0),
    (6, 1),
];

/// 停服以后：收回过的盒子（记录从 `record_reclaimed` 开始）和盘上逐字段比，返回比了几个。
/// After a shutdown: compare the boxes reclaimed since `record_reclaimed` with the disk field by
/// field. Returns how many there were.
pub(super) fn compare_with_disk(server: &mut Harness) -> (usize, UnloadCounters) {
    let host = &mut server.world.master.host;
    assert!(!host.unsaved());
    let facts = mc_bamboo_data::dimension::DimensionFacts::of(mc_bamboo_core::DimId::Overworld);
    let (reclaimed, seen) = host.take_reclaimed();
    let compared = reclaimed.len();
    for (pos, always) in reclaimed {
        let [chunk, entities, poi] = host.io().expect("接了存档").read_for_check(pos);
        let saved = crate::chunk_codec::PackedChunk {
            chunk,
            entities,
            poi,
        };
        assert!(saved.chunk.is_some(), "{pos:?} 不在盘上");
        if let Err(difference) = disk_check::same_content(pos, &saved, &always, facts, true) {
            panic!("{pos:?} 和每次都写的不一样：{difference}");
        }
    }
    (compared, seen)
}

struct World {
    server: Harness,
    root: std::path::PathBuf,
    drive: (usize, usize),
    /// 故意漏掉的标记。 / Marks dropped on purpose.
    missed: u16,
    trusting: bool,
    unloads: UnloadCounters,
}

impl World {
    /// `drive` 是岛线程数（0 = 齐步）和计算线程数。
    /// `drive` is the island threads (0 = lockstep) and the compute threads.
    fn new(root: &std::path::Path, drive: (usize, usize), missed: u16, trusting: bool) -> Self {
        let mut world = Self {
            server: Self::open(root, drive),
            root: root.to_owned(),
            drive,
            missed,
            trusting,
            unloads: UnloadCounters::default(),
        };
        world.set_up();
        world
    }

    fn open(root: &std::path::Path, (islands, compute): (usize, usize)) -> Harness {
        Harness::new_islands_hybrid_with_save(2, root, islands, compute, false)
    }

    fn set_up(&mut self) {
        self.server.set_reclaim_delay(2);
        self.server
            .world
            .master
            .host
            .record_reclaimed(self.trusting);
        self.command("gamerule random_tick_speed 400");
        self.command("gamerule spawn_mobs false");
        self.each_region(|region, missed| region.dirty.missed = missed);
    }

    fn each_region(&mut self, mut f: impl FnMut(&mut Region, u16)) {
        for id in self.server.world.islands.ids() {
            if let Some(island) = self.server.world.islands.get_mut(id) {
                f(&mut island.region, self.missed);
            }
        }
    }

    fn command(&mut self, line: &str) {
        self.server
            .world
            .accept_message(Inbound::ConsoleCommand(line.to_owned()));
    }

    fn save(&mut self, command: SaveCommand) {
        self.server.world.master.global.save_requests.push(command);
    }

    fn force(&mut self, pos: ChunkPos, forced: bool) {
        self.server
            .world
            .apply_ticket_ops([TicketOp::Forced { pos, forced }]);
    }

    fn fail_writes(&mut self, fail: bool) {
        let io = self.server.world.master.host.io().expect("接了存档");
        io.fail_writes_for_test(fail);
    }

    /// 写盘失败，或者一直积压着不交出去。 / Writes fail, or pile up without being handed over.
    fn disturb_writes(&mut self, on: bool, fail: bool) {
        if fail {
            self.fail_writes(on);
        } else {
            self.server.world.master.host.hold_paced_writes(on);
        }
    }

    fn ticks(&mut self, ticks: u64) {
        for _ in 0..ticks {
            self.server.tick();
            // 新建的岛也要带上「故意漏掉」。 / New islands need the dropped marks too.
            if self.missed != 0 {
                self.each_region(|region, missed| region.dirty.missed = missed);
            }
        }
    }

    fn region_of(&mut self, chunk: ChunkPos) -> Option<&mut Region> {
        let id = self.server.world.islands.island_of_chunk(chunk)?;
        Some(&mut self.server.world.islands.get_mut(id)?.region)
    }

    /// 停服，把每个收回过的盒子和盘上比，再重开。
    /// Shut down, compare every reclaimed box with the disk, and reopen.
    fn restart(&mut self) {
        self.fail_writes(false);
        self.server.shut_down();
        let (_, seen) = compare_with_disk(&mut self.server);
        self.unloads.whole += seen.whole;
        self.unloads.entities += seen.entities;
        self.unloads.nothing += seen.nothing;
        self.server = Self::open(&self.root, self.drive);
        self.set_up();
    }

    fn step(&mut self, rng: &mut Rng) {
        let (cx, cz) = rng.pick(&CHUNKS);
        let chunk = ChunkPos::new(cx, cz);
        let column = [0, 15, 5, 9].map(|edge| edge + i32::from(edge == 5) * rng.below(3) as i32);
        let at = BlockPos::new(
            cx * 16 + rng.pick(&column),
            -60 + rng.below(3) as i32,
            cz * 16 + rng.pick(&column),
        );
        let (x, y, z) = (at.x, at.y, at.z);
        let count = 1 + rng.below(60);
        match rng.below(34) {
            0..=4 => self.force(chunk, true),
            5..=9 => self.force(chunk, false),
            10 => {
                // 只写方块，不标上层，放在没有方块实体的那一层。
                // Blocks alone, no upper-layer mark, on a layer without block entities.
                let at = BlockPos::new(x, -56, z);
                let block = rng.pick(&[blocks::STONE, blocks::GLOWSTONE, blocks::GOLD_BLOCK, 0]);
                if let Some(region) = self.region_of(chunk) {
                    region.chunks.set_block(at, block);
                }
            }
            11 | 12 => self.command(&format!(
                "setblock {x} {y} {z} barrel{{Items:[{{Slot:3b,id:\"stone\",count:{count}}}]}}"
            )),
            13 | 14 => self.command(&format!(
                "item replace block {x} {y} {z} container.1 with dirt {count}"
            )),
            15 => self.command(&format!(
                "data merge block {x} {y} {z} {{CustomName:\"n{count}\"}}"
            )),
            16 => self.command(&format!(
                "setblock {x} {y} {z} furnace{{lit_time_remaining:900s,lit_total_time:1600s,Items:[{{Slot:0b,id:\"raw_iron\",count:{count}}}]}}"
            )),
            17 => self.command(&format!(
                "setblock {x} {y} {z} hopper{{Items:[{{Slot:0b,id:\"stone\",count:{count}}}]}}"
            )),
            18 => {
                let block = rng.pick(&[
                    "redstone_block",
                    "redstone_wire",
                    "comparator[facing=east]",
                    "repeater[delay=4]",
                    "observer[facing=up]",
                    "redstone_lamp",
                    "air",
                ]);
                self.command(&format!("setblock {x} {y} {z} {block}"));
            }
            19 => {
                // 只改容器、只有上层的标记；一半记成随机刻里的自然生长。
                // A container alone, marked only in the upper layer; half of them as growth.
                let growing = rng.below(2) == 0;
                if let Some(region) = self.region_of(chunk) {
                    region.dirty.set_growing(growing);
                    let filled = region.containers.in_chunk(chunk).map(|(at, _)| at).next();
                    if let Some(at) = filled {
                        let entry = region.containers.get_mut(&at).expect("刚找到");
                        entry.slots[0] = mc_bamboo_protocol::item::ItemStack::new(1, count as i32);
                        region.touch(at);
                    } else {
                        let at = BlockPos::new(x, -55, z);
                        region.chunks.set_block(at, blocks::MELON);
                    }
                    region.dirty.set_growing(false);
                }
            }
            20 => {
                let plant = rng.pick(&["wheat[age=1]", "oak_sapling", "sugar_cane", "kelp"]);
                self.command(&format!("setblock {x} -61 {z} farmland[moisture=7]"));
                self.command(&format!("setblock {x} -60 {z} {plant}"));
            }
            21 => {
                let delay = 1 + rng.below(4000) as i32;
                if let Some(region) = self.region_of(chunk) {
                    let block = mc_bamboo_blocks::BlockState(blocks::OBSERVER).block_id();
                    region
                        .block_ticks
                        .schedule(at, block, delay, TickPriority::Normal);
                }
            }
            22 => self.command(&format!("setblock {x} {y} {z} water")),
            23 | 24 => {
                let kind = rng.pick(&["pig", "armor_stand", "chest_minecart", "bee"]);
                self.command(&format!("summon {kind} {x} {y} {z}"));
            }
            25 => self.command(&format!(
                "kill @e[x={},y=-64,z={},dx=15,dy=60,dz=15]",
                cx * 16,
                cz * 16
            )),
            26 => {
                let block = rng.pick(&["white_bed", "composter", "bell", "beehive", "lectern"]);
                self.command(&format!("setblock {x} {y} {z} {block}"));
            }
            27 => {
                // 村民占住工作方块只改兴趣点的票。 / Claiming a job site changes only its POI ticket.
                if let Some(region) = self.region_of(chunk) {
                    let _ = region.poi.take(
                        |_| true,
                        |_, _| true,
                        BlockPos::new(cx * 16 + 8, -60, cz * 16 + 8),
                        24,
                    );
                }
            }
            28 => self.save(SaveCommand::SaveOff),
            29 => self.save(SaveCommand::SaveOn),
            30 => self.save(SaveCommand::SaveAll {
                flush: rng.below(2) == 0,
                source: PlayerId(1),
            }),
            31 => self.disturb_writes(true, rng.below(2) == 0),
            32 => self.disturb_writes(false, rng.below(2) == 0),
            _ => self.command(&format!(
                "setblock {x} {y} {z} command_block{{Command:\"say {count}\",auto:1b}}"
            )),
        }
        let wait = rng.pick(&[0, 0, 1, 1, 3, 12]);
        self.ticks(wait);
    }
}

/// 一个种子跑几轮「随机操作、停服、比对、重开」。
fn run(seed: u64, drive: (usize, usize), missed: u16, trusting: bool) -> UnloadCounters {
    let tmp = D6TempDir::new(&format!("unload-{seed}-{missed}-{trusting}"));
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut world = World::new(&tmp.0, drive, missed, trusting);
    for _ in 0..4 {
        for _ in 0..90 {
            world.step(&mut rng);
        }
        // 静一阵：该存的都存下，再卸载、停服时大多不用写。
        // A quiet spell: what is due gets saved, so most of what follows needs no write.
        world.disturb_writes(false, true);
        world.disturb_writes(false, false);
        world.save(SaveCommand::SaveOn);
        world.ticks(230);
        world.restart();
    }
    world.unloads
}

/// 存好以后没改过的：卸载、重新加载、停服都不写，有实体的只写实体；改过一格的照写。
/// Saved and unchanged since: unload, reload and shutdown write nothing, or only the entities
/// where there are any. One edited block is written.
#[test]
fn unchanged_chunks_are_not_written_again() {
    for drive in [(0, 0), (2, 2)] {
        let tmp = D6TempDir::new(&format!("unchanged-{}", drive.0));
        let mut world = World::new(&tmp.0, drive, 0, false);
        world.command("gamerule random_tick_speed 0");
        let chunks = [(0, 0), (8, 0), (5, 0)].map(|(x, z)| ChunkPos::new(x, z));
        for pos in chunks {
            world.force(pos, true);
        }
        world.ticks(60);
        for pos in chunks {
            let (x, z) = (pos.x * 16 + 8, pos.z * 16 + 8);
            world.command(&format!("setblock {x} -60 {z} barrel"));
        }
        world.command("summon armor_stand 88 -60 4");
        world.ticks(2);
        world.save(SaveCommand::SaveAll {
            flush: true,
            source: PlayerId(1),
        });
        world.ticks(60);
        let counts = |world: &mut World| {
            let host = &mut world.server.world.master.host;
            let (_, unloads) = host.take_reclaimed();
            (unloads.whole, unloads.entities, unloads.nothing)
        };
        for pos in chunks {
            world.force(pos, false);
        }
        world.ticks(60);
        assert_eq!(counts(&mut world), (0, 1, 2), "{drive:?}");
        for pos in chunks {
            world.force(pos, true);
        }
        world.ticks(60);
        // 第一次改马上就存，第二次还在 10 秒冷却里。
        // The first edit is saved at once; the second is still within the 10-second cooldown.
        for count in [5, 6] {
            world.command(&format!(
                "item replace block 8 -60 8 container.1 with dirt {count}"
            ));
            world.ticks(20);
        }
        for pos in chunks {
            world.force(pos, false);
        }
        world.ticks(60);
        assert_eq!(counts(&mut world), (1, 2, 3), "{drive:?}");
        world.force(chunks[1], true);
        world.ticks(60);
        world.server.shut_down();
        assert_eq!(counts(&mut world), (1, 2, 4), "{drive:?}");
    }
}

/// 三种驱动各跑一个种子；`UNLOAD_SEEDS=起-止` 跑一段种子，改这里的代码时用。
/// One seed per drive; `UNLOAD_SEEDS=from-to` runs a range, for work on this code.
#[test]
fn random_edits_survive_unloads_and_restarts() {
    let range = std::env::var("UNLOAD_SEEDS").ok().and_then(|range| {
        let (from, to) = range.split_once('-')?;
        Some((from.parse::<u64>().ok()?, to.parse::<u64>().ok()?))
    });
    let mut skipped = 0;
    for (index, drive) in [(0, 0), (2, 0), (2, 2)].into_iter().enumerate() {
        let (from, to) = range.unwrap_or((index as u64 + 1, index as u64 + 1));
        for seed in from..=to {
            let unloads = run(seed, drive, 0, false);
            assert!(unloads.whole > 0, "{unloads:?}");
            skipped += unloads.nothing + unloads.entities;
        }
    }
    assert!(skipped > 30, "没改过的要真的省下来：{skipped}");
}

/// 改坏确认：任意漏掉一种标记，随机操作都要抓得到。兜底的那几张表另有一份自己的记录，漏上层内容的
/// 标记时要连它一起漏掉才看得出来。
/// Break-it checks: dropping any one kind of mark is caught. The tables keep a backstop of their
/// own, so dropping upper-layer marks shows only with the backstop dropped too. Each is tried first
/// with a seed known to catch it; `UNLOAD_SEEDS` looks for new ones.
#[test]
fn every_kind_of_mark_matters() {
    let search = std::env::var("UNLOAD_SEEDS").is_ok();
    let caught = |missed: u16, trusting: bool, known: u64| {
        let known = (!search).then_some(known);
        known.into_iter().chain(1..=40).find(|&seed| {
            let result = std::panic::catch_unwind(|| run(seed, (0, 0), missed, trusting));
            result.is_err_and(|panic| {
                let message = panic.downcast_ref::<String>().cloned().unwrap_or_default();
                assert!(
                    message.contains("没写盘") || message.contains("不一样"),
                    "{message}"
                );
                true
            })
        })
    };
    std::thread::scope(|scope| {
        for (name, missed, trusting, known) in [
            ("方块和光照", miss::BLOCKS, false, 6),
            ("上层内容", miss::CONTENT | miss::TOUCHED, false, 2),
            ("自然生长", miss::GROWTH | miss::TOUCHED, false, 22),
            ("计划刻", miss::BLOCK_TICKS, false, 16),
            ("方块实体", miss::BLOCK_ENTITIES, false, 1),
            ("兴趣点", miss::POI, false, 1),
            ("实体", miss::ENTITIES, false, 1),
            ("写失败和在途的写", 0, true, 4),
        ] {
            let caught = &caught;
            scope.spawn(move || {
                let _bound = mc_bamboo_data::world_data::bind_built_in();
                let seed = caught(missed, trusting, known);
                println!("{name}: {seed:?}");
                assert!(seed.is_some(), "漏掉{name}没有被抓到");
            });
        }
    });
}
