//! 卸载、停服时没改过的区块不写盘，改过的一个都不能漏。
//!
//! 主要靠随机操作：放方块、改容器、长植物、排计划刻、实体进出、邻居的光、红石、岛拆合、写盘失败
//! 再恢复、`/save-off`、会自己走的方块实体、插件数据，中间随机穿插卸载、重新加载、停服重开，主世界、
//! 下界、末地都跑。每次收回的盒子都另外完整编一份，也就是
//! 「每次都写」的老做法会写下的内容，停服以后逐个和盘上比；中途也随时抽查卸载完了的，那就是进程被强杀
//! 时留下的样子。改坏确认见 [`every_kind_of_mark_matters`]。
//!
//! Unloads and shutdown skip unchanged chunks and must never miss a changed one. Random edits of
//! every kind run between random unloads, reloads and restarts, in all three dimensions; each
//! reclaimed box is also encoded whole, which is what always writing would have left on disk, and
//! compared with the disk after the shutdown. Settled unloads are also compared along the way:
//! that is what a killed process would leave behind.

use mc_bamboo_blocks::ticks::TickPriority;
use mc_bamboo_core::{BlockPos, ChunkPos, DimId};
use mc_bamboo_data::{blocks, dimension::DimensionFacts};
use mc_bamboo_nbt::Tag;
use mc_bamboo_world::director::TicketOp;

use super::tests::{D6TempDir, Harness};
use crate::{
    chunk_codec::PackedChunk,
    container::ContainerKind,
    director_host::{DirectorHost, UnloadCounters},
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
pub(super) fn compare_with_disk(server: &mut Harness, dim: DimId) -> (usize, UnloadCounters) {
    let host = server.world.master.host.get_mut(dim).expect("开过");
    assert!(!host.unsaved());
    let (reclaimed, seen) = host.take_reclaimed();
    let compared = reclaimed.len();
    assert_on_disk(host, dim, reclaimed);
    (compared, seen)
}

fn assert_on_disk(
    host: &DirectorHost,
    dim: DimId,
    boxes: impl IntoIterator<Item = (ChunkPos, PackedChunk)>,
) {
    let facts = DimensionFacts::of(dim);
    for (pos, always) in boxes {
        let [chunk, entities, poi] = host.io().expect("接了存档").read_for_check(pos);
        let saved = PackedChunk {
            chunk,
            entities,
            poi,
        };
        assert!(saved.chunk.is_some(), "{pos:?} 没写盘，不在盘上");
        if let Err(difference) = disk_check::same_content(pos, &saved, &always, facts, true) {
            panic!("{pos:?} 和每次都写的不一样：{difference}");
        }
    }
}

/// 自己有状态的方块实体，放下时就带着内容。
/// Block entities with a state of their own, placed with something in them.
const MACHINES: [&str; 22] = [
    "brewing_stand{Fuel:20b,BrewTime:300s,Items:[{Slot:0b,id:\"potion\",count:1,components:{potion_contents:{potion:\"water\"}}},{Slot:3b,id:\"nether_wart\",count:2}]}",
    "campfire{Items:[{Slot:0b,id:\"beef\",count:1}],CookingTimes:[I;5,0,0,0],CookingTotalTimes:[I;600,0,0,0]}",
    "bee_nest{bees:[{entity_data:{id:\"bee\"},ticks_in_hive:0,min_ticks_in_hive:60}]}",
    "jukebox[has_record=true]{RecordItem:{id:\"music_disc_cat\",count:1},ticks_since_song_started:5L}",
    "crafter{crafting_ticks_remaining:3,disabled_slots:[I;1,4]}",
    "chiseled_bookshelf[slot_0_occupied=true]{Items:[{Slot:0b,id:\"book\",count:1}],last_interacted_slot:0}",
    "lectern[has_book=true]{Book:{id:\"written_book\",count:1,components:{\"written_book_content\":{title:\"a\",author:\"b\",pages:[\"1\",\"2\",\"3\"]}}},Page:1}",
    "oak_sign{front_text:{messages:[\"a\",\"b\",\"c\",\"d\"]}}",
    "decorated_pot{item:{id:\"stick\",count:3}}",
    "spawner{Delay:9s,SpawnData:{entity:{id:\"pig\"}},SpawnPotentials:[{weight:1,data:{entity:{id:\"pig\"}}},{weight:1,data:{entity:{id:\"cow\"}}}]}",
    "trial_spawner",
    "vault",
    "beacon{primary_effect:\"haste\"}",
    "conduit",
    "sculk_sensor",
    "sculk_shrieker[can_summon=true]",
    "sculk_catalyst",
    "end_gateway{Age:180L}",
    "suspicious_sand{LootTable:\"archaeology/desert_well\",LootTableSeed:3L}",
    "chest{LootTable:\"chests/simple_dungeon\",LootTableSeed:7L}",
    "creaking_heart",
    "daylight_detector",
];

struct World {
    server: Harness,
    dim: DimId,
    root: std::path::PathBuf,
    drive: (usize, usize),
    /// 故意漏掉的标记。 / Marks dropped on purpose.
    missed: u16,
    trusting: bool,
    /// 装着插件，随机操作里加上插件的各种写入。 / With plugins: random steps include their writes.
    plugins: bool,
    /// 每种插件写入做成了几次。 / How often each kind of plugin write went through.
    written: [u32; PLUGIN_WRITES as usize],
    unloads: UnloadCounters,
}

/// 什么都不听：装上只为了让接口能用，写入由 [`World::plugin_write`] 直接调。
/// Hears nothing: installed so that the interface works, with [`World::plugin_write`] calling it.
struct Writer;

impl bamboo_plugin::Plugin for Writer {
    fn on_load(_: &bamboo_plugin::Registrar) -> Result<Self, bamboo_plugin::Status> {
        Ok(Self)
    }
}
bamboo_plugin::export_plugin!(Writer, static_when = test);

/// 插件写入有几种，见 [`World::plugin_write`]。 / The kinds of plugin writes there are.
const PLUGIN_WRITES: u64 = 12;

impl World {
    /// `drive` 是岛线程数（0 = 齐步）和计算线程数。
    /// `drive` is the island threads (0 = lockstep) and the compute threads.
    fn new(
        root: &std::path::Path,
        dim: DimId,
        drive: (usize, usize),
        missed: u16,
        trusting: bool,
    ) -> Self {
        let mut world = Self {
            dim,
            server: Self::open(root, drive),
            root: root.to_owned(),
            drive,
            missed,
            trusting,
            plugins: false,
            written: Default::default(),
            unloads: UnloadCounters::default(),
        };
        world.set_up();
        world
    }

    fn open(root: &std::path::Path, (islands, compute): (usize, usize)) -> Harness {
        Harness::new_islands_hybrid_with_save(2, root, islands, compute, false)
    }

    fn set_up(&mut self) {
        assert!(self.server.world.ensure_host(self.dim));
        let trusting = self.trusting;
        self.host().set_reclaim_delay(2);
        self.host().record_reclaimed(trusting);
        self.command("gamerule random_tick_speed 400");
        self.command("gamerule spawn_mobs false");
        self.each_region(|region, missed| region.dirty.missed = missed);
        if self.plugins {
            let mut loader = mc_bamboo_plugin::Loader::default();
            unsafe { loader.register("writer", std::path::Path::new("."), bamboo_plugin_v1()) }
                .expect("描述符是好的");
            let hooks = loader.freeze().expect("登记得上");
            self.server.world.install_plugins(hooks, false);
        }
    }

    fn host(&mut self) -> &mut DirectorHost {
        let host = self.server.world.master.host.get_mut(self.dim);
        host.expect("建好了")
    }

    /// 高度按主世界超平坦写，别的维度的地面高 64 格。
    /// Heights are written for the overworld superflat; the other floors sit 64 blocks higher.
    fn lift(&self) -> i32 {
        if self.dim == DimId::Overworld { 0 } else { 64 }
    }

    fn each_region(&mut self, mut f: impl FnMut(&mut Region, u16)) {
        for id in self.server.world.islands.ids() {
            if let Some(island) = self.server.world.islands.get_mut(id) {
                f(&mut island.region, self.missed);
            }
        }
    }

    fn command(&mut self, line: &str) {
        let line = format!("execute in {} run {line}", self.dim.key());
        self.server
            .world
            .accept_message(Inbound::ConsoleCommand(line));
    }

    fn save(&mut self, command: SaveCommand) {
        self.server.world.master.global.save_requests.push(command);
    }

    fn force(&mut self, pos: ChunkPos, forced: bool) {
        self.server
            .world
            .apply_ticket_ops_in(self.dim, [TicketOp::Forced { pos, forced }]);
    }

    /// 写盘失败的几份（见 `ChunkIo::fail_writes_for_test`），0 是都写得成。
    /// The parts of writes that fail (see `ChunkIo::fail_writes_for_test`); 0 lets all land.
    fn fail_writes(&mut self, parts: u8) {
        let io = self.host().io().expect("接了存档");
        io.fail_writes_for_test(parts);
    }

    /// 写盘失败，或者一直积压着不交出去。 / Writes fail, or pile up without being handed over.
    fn disturb_writes(&mut self, failing: u8, held: bool) {
        self.fail_writes(failing);
        self.host().hold_paced_writes(held);
    }

    /// 这时强杀进程的话：卸载完了的都在盘上。
    /// Were the process killed now, every settled unload is on disk.
    fn check_settled(&mut self) {
        let (dim, host) = (self.dim, self.host());
        assert_on_disk(host, dim, host.settled_reclaimed());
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
        let id = self
            .server
            .world
            .islands
            .island_of_chunk_in(self.dim, chunk)?;
        Some(&mut self.server.world.islands.get_mut(id)?.region)
    }

    /// 停服，把每个收回过的盒子和盘上比，再重开。
    /// Shut down, compare every reclaimed box with the disk, and reopen.
    fn restart(&mut self) {
        self.fail_writes(0);
        self.server.shut_down();
        let (_, seen) = compare_with_disk(&mut self.server, self.dim);
        self.unloads.whole += seen.whole;
        self.unloads.entities += seen.entities;
        self.unloads.nothing += seen.nothing;
        self.server = Self::open(&self.root, self.drive);
        self.set_up();
    }

    fn step(&mut self, rng: &mut Rng) {
        let (x, z) = rng.pick(&CHUNKS);
        let chunk = ChunkPos::new(x, z);
        if self.plugins && rng.below(3) == 0 {
            self.plugin_write(rng, chunk);
        } else {
            let operation = rng.below(46);
            self.edit(rng, chunk, operation);
        }
        let wait = rng.pick(&[0, 0, 1, 1, 3, 12]);
        self.ticks(wait);
    }

    /// 加载一个存好的区块，最多改一样，马上卸载：漏一处标记没有别的改动替它遮着。改完存一次的，
    /// 那次写失败或者还没交出去。
    /// Load one saved chunk, make at most a single edit, and unload: nothing else hides a missed
    /// mark. Where the edit is saved first, that write fails or is still held back.
    fn single_edit(&mut self, rng: &mut Rng) {
        // 最后三个什么都不改，只让区块里的机器自己走。
        // The last three edit nothing and leave the machines there to run by themselves.
        const EDITS: [u64; 17] = [
            10, 11, 13, 15, 16, 19, 21, 21, 23, 25, 27, 33, 40, 42, 44, 44, 44,
        ];
        let (x, z) = rng.pick(&CHUNKS);
        let chunk = ChunkPos::new(x, z);
        self.force(chunk, true);
        self.ticks(8);
        if self.plugins && rng.below(4) != 0 {
            self.plugin_write(rng, chunk);
        } else {
            let edit = rng.pick(&EDITS);
            self.edit(rng, chunk, edit);
        }
        let saved = rng.below(3);
        if saved > 0 {
            let failing = if saved == 1 {
                1 + rng.below(7) as u8
            } else {
                0
            };
            self.disturb_writes(failing, saved == 2);
            self.save(SaveCommand::SaveAll {
                flush: false,
                source: PlayerId(1),
            });
            self.ticks(2);
        }
        self.force(chunk, false);
        self.ticks(5);
        self.disturb_writes(0, false);
        self.ticks(3);
        self.check_settled();
    }

    /// 插件接口里会改区块内容的，随便挑一样，在岛上照插件那样调。
    /// One of the plugin calls that change what a chunk holds, made on the island as plugins do.
    fn plugin_write(&mut self, rng: &mut Rng, chunk: ChunkPos) {
        use mc_bamboo_plugin::{
            BlocksContext, Context, SlotChange,
            abi::{Area, BlockPos as At, BlockWrite, DataTarget, Location},
        };
        use mc_bamboo_protocol::item::ItemStack;
        let what = rng.below(PLUGIN_WRITES);
        let (dim, lift) = (self.dim.index() as u64, self.lift());
        let edge = rng.pick(&[0, 5, 8, 15]);
        let at = At {
            x: chunk.x * 16 + edge,
            y: -60 + lift + rng.below(3) as i32,
            z: chunk.z * 16 + rng.pick(&[0, 5, 8, 15]),
        };
        let size = rng.pick(&[1, 4, 16]);
        let low = At {
            x: chunk.x * 16,
            y: -48 + lift,
            z: chunk.z * 16,
        };
        let mut area = Area {
            dimension: dim,
            min: low,
            max: At {
                x: low.x + size,
                y: low.y + size,
                z: low.z + size,
            },
        };
        let state =
            u64::from(rng.pick(&[blocks::STONE, blocks::GLOWSTONE, blocks::CHEST, blocks::AIR]));
        // 几千个箱子的区块编码太慢，箱子只铺一层。
        // Chunks with thousands of chests take too long to encode: lay a single layer of them.
        if state == u64::from(blocks::CHEST) {
            area.max.y = low.y;
        }
        let edit = rng.pick(&[
            mc_bamboo_plugin::abi::EDIT_QUIET,
            mc_bamboo_plugin::abi::EDIT_ALL,
        ]);
        let count = 1 + rng.below(60) as i32;
        let Some(region) = self.region_of(chunk) else {
            return;
        };
        let kept = region.containers.in_chunk(chunk).map(|(at, _)| at).next();
        let kept = kept.map(|at| At {
            x: at.x,
            y: at.y,
            z: at.z,
        });
        let entity = region
            .entities
            .snapshot_chunk(chunk)
            .and_then(|e| Some(e.rows().first()?.public.uid))
            .map(|uid| crate::plugin::handle(PlayerId(uid)));
        let mut value = |fields: &mut mc_bamboo_plugin::fields::Fields| {
            fields.retain(|(key, _)| key != "n");
            fields.push(("n".to_owned(), Tag::Int(count)));
            Ok(true)
        };
        let done = crate::plugin::scoped(region, |_, api, _| match what {
            0 => api.write_block(dim, at, state) == mc_bamboo_plugin::abi::Status::OK,
            1 => api.fill_blocks(area, state, &[], edit).is_ok_and(|n| n > 0),
            2 => {
                let cells: Vec<_> = (0..40)
                    .map(|n| BlockWrite {
                        pos: At {
                            x: low.x + n % 16,
                            y: low.y,
                            z: low.z + n / 16,
                        },
                        reserved: 0,
                        state,
                    })
                    .collect();
                api.write_blocks(dim, &cells, edit).is_ok_and(|n| n > 0)
            }
            3 => api.set_biome(area, count as u32).is_ok_and(|n| n > 0),
            4 => kept.is_some_and(|at| {
                let stone = mc_bamboo_plugin::abi::Item { id: 1, count };
                api.set_container_slot(dim, at, 0, stone).is_ok()
            }),
            5 => kept.is_some_and(|at| {
                let name = Tag::Compound(vec![(
                    "CustomName".to_owned(),
                    Tag::String(format!("p{count}")),
                )]);
                let mut bytes = Vec::new();
                name.write_network(&mut bytes);
                api.write_block_entity(dim, at, &bytes).is_ok()
            }),
            6 => kept.is_some_and(|at| {
                let change = SlotChange {
                    slot: 5,
                    expected: ItemStack::empty(),
                    replacement: ItemStack::new(1, count),
                };
                api.commit_slots(DataTarget::block_entity(dim, at), &[change]) == Ok(-1)
            }),
            7 => api
                .edit_persistent(DataTarget::chunk(dim, chunk.x, chunk.z), &mut value)
                .is_ok(),
            8 => kept.is_some_and(|at| {
                let target = DataTarget::block_entity(dim, at);
                api.edit_persistent(target, &mut value).is_ok()
            }),
            9 => entity.is_some_and(|entity| {
                api.edit_persistent(DataTarget::entity(entity), &mut value)
                    .and_then(|()| api.set_entity_tag(entity, &format!("t{count}"), 1))
                    .is_ok()
            }),
            10 => entity.is_some_and(|entity| api.remove_entity(entity).is_ok()),
            _ => {
                let pig = mc_bamboo_data::registries::entity_type::PIG;
                let place = Location {
                    dimension: dim,
                    x: f64::from(at.x) + 0.5,
                    y: f64::from(at.y),
                    z: f64::from(at.z) + 0.5,
                };
                api.spawn_entity(pig, place).is_ok()
            }
        });
        self.written[what as usize] += u32::from(done == Some(true));
    }

    fn edit(&mut self, rng: &mut Rng, chunk: ChunkPos, operation: u64) {
        let (cx, cz) = (chunk.x, chunk.z);
        let column = [0, 15, 5, 9].map(|edge| edge + i32::from(edge == 5) * rng.below(3) as i32);
        let at = BlockPos::new(
            cx * 16 + rng.pick(&column),
            -60 + self.lift() + rng.below(3) as i32,
            cz * 16 + rng.pick(&column),
        );
        let (x, y, z) = (at.x, at.y, at.z);
        let count = 1 + rng.below(60);
        match operation {
            0..=4 => self.force(chunk, true),
            5..=9 => self.force(chunk, false),
            10 => {
                // 只写方块，不标上层，放在没有方块实体的那一层。
                // Blocks alone, no upper-layer mark, on a layer without block entities.
                let at = BlockPos::new(x, -56 + self.lift(), z);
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
                let bare = BlockPos::new(x, -55 + self.lift(), z);
                if let Some(region) = self.region_of(chunk) {
                    region.dirty.set_growing(growing);
                    // 唱片机不能这样直接换：在放的歌要跟着唱片停，游戏里都走 `setTheItem`。
                    // Not a jukebox: its song must stop with the disc, which `setTheItem` does.
                    let filled = region
                        .containers
                        .in_chunk(chunk)
                        .find(|(_, entry)| entry.kind != ContainerKind::Jukebox)
                        .map(|(at, _)| at);
                    if let Some(at) = filled {
                        let entry = region.containers.get_mut(&at).expect("刚找到");
                        entry.slots[0] = mc_bamboo_protocol::item::ItemStack::new(1, count as i32);
                        region.touch(at);
                    } else {
                        region.chunks.set_block(bare, blocks::MELON);
                    }
                    region.dirty.set_growing(false);
                }
            }
            20 => {
                let plant = rng.pick(&["wheat[age=1]", "oak_sapling", "sugar_cane", "kelp"]);
                let ground = -61 + self.lift();
                self.command(&format!("setblock {x} {ground} {z} farmland[moisture=7]"));
                self.command(&format!("setblock {x} {} {z} {plant}", ground + 1));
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
                "kill @e[x={},y={},z={},dx=15,dy=60,dz=15]",
                cx * 16,
                -64 + self.lift(),
                cz * 16
            )),
            26 => {
                let block = rng.pick(&["white_bed", "composter", "bell", "beehive", "lectern"]);
                self.command(&format!("setblock {x} {y} {z} {block}"));
            }
            27 => {
                // 村民占住工作方块只改兴趣点的票。 / Claiming a job site changes only its POI ticket.
                let center = BlockPos::new(cx * 16 + 8, -60 + self.lift(), cz * 16 + 8);
                if let Some(region) = self.region_of(chunk) {
                    let _ = region.poi.take(
                        |_| true,
                        |_, _| true,
                        center,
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
            // 三份里随便哪几份写不成，别的写下了。
            // Any of the three parts fail while the others land.
            31 => self.disturb_writes(1 + rng.below(7) as u8, false),
            32 => self.disturb_writes(0, rng.below(2) == 0),
            33..=38 => {
                let machine = rng.pick(&MACHINES);
                if machine.starts_with("beacon") {
                    let (x0, x1, z0, z1, y) = (x - 1, x + 1, z - 1, z + 1, y - 1);
                    self.command(&format!("fill {x0} {y} {z0} {x1} {y} {z1} iron_block"));
                }
                self.command(&format!("setblock {x} {y} {z} {machine}"));
            }
            39 => self.command(&format!(
                "clone {} {y} {} {} {} {} {x} {} {z}",
                cx * 16,
                cz * 16,
                cx * 16 + 6,
                y + 1,
                cz * 16 + 6,
                y + 3
            )),
            40 => {
                let biome = rng.pick(&["desert", "plains", "swamp"]);
                self.command(&format!("fillbiome {x} {y} {z} {x} {y} {z} {biome}"));
            }
            41 => {
                // 实体去别的区块、别的维度，载具带着乘客。
                // Entities leave for another chunk or dimension; a vehicle carries a passenger.
                let (tx, tz) = rng.pick(&CHUNKS);
                let (tx, tz) = (tx * 16 + 8, tz * 16 + 8);
                let here = format!("@e[x={},y={y},z={},dx=15,dy=9,dz=15,limit=1", cx * 16, cz * 16);
                self.command(&match rng.below(3) {
                    0 => format!("tp {here}] {tx} {y} {tz}"),
                    1 => format!("execute as {here}] in the_end run tp @s {tx} 70 {tz}"),
                    _ => format!("summon minecart {x} {y} {z} {{Passengers:[{{id:\"pig\"}}]}}"),
                });
            }
            42 => {
                // 插件写区块、方块实体和实体上的数据，走的是同几个入口；不另外标脏。
                // Plugin data on a chunk, a block entity and an entity, through the same entry
                // points, without the extra mark.
                let value = Tag::Compound(vec![("n".to_owned(), Tag::Int(count as i32))]);
                let what = rng.below(3);
                if let Some(region) = self.region_of(chunk) {
                    if what == 0 {
                        let edited: Option<Result<bool, ()>> =
                            region.chunks.edit_preserved_fields(chunk, |root| {
                                root.retain(|(key, _)| key != "ChunkBukkitValues");
                                root.push(("ChunkBukkitValues".to_owned(), value));
                                Ok(true)
                            });
                        assert_eq!(edited, Some(Ok(true)), "加载着");
                    } else if what == 1 {
                        let filled = region.containers.in_chunk(chunk).map(|(at, _)| at).next();
                        let name = filled.and_then(|at| {
                            crate::region::block_entity_cell::type_name(region, at)
                        });
                        if let (Some(at), Some(name)) = (filled, name) {
                            let mut tag =
                                crate::region::block_entity_cell::with_metadata(&[], name, at);
                            if let Tag::Compound(root) = &mut tag {
                                root.push(("PublicBukkitValues".to_owned(), value));
                            }
                            region.chunks.set_preserved_block_entity(at, tag);
                        }
                    } else if let Some(uid) = region.entities.snapshot_chunk(chunk).and_then(|e| {
                        e.rows().first().map(|row| row.public.uid)
                    }) && let Tag::Compound(fields) = value
                    {
                        region.entities.persistent_data_mut().insert(uid, fields);
                    }
                }
            }
            43 => {
                // 边界缩过来又放开，区块里的机器停住再走。
                // The border closes in and opens again, pausing the machines in these chunks.
                let size = rng.pick(&[20, 90, 59_999_968]);
                self.command(&format!("worldborder set {size}"));
            }
            44 => self.check_settled(),
            _ => self.command(&format!(
                "setblock {x} {y} {z} command_block{{Command:\"say {count}\",auto:1b}}"
            )),
        }
    }
}

/// 一个种子跑几轮「随机操作、停服、比对、重开」。
fn run(
    seed: u64,
    dim: DimId,
    drive: (usize, usize),
    missed: u16,
    trusting: bool,
) -> UnloadCounters {
    let tmp = D6TempDir::new(&format!("unload-{dim}-{seed}-{missed}-{trusting}"));
    let mut world = World::new(&tmp.0, dim, drive, missed, trusting);
    run_in(&mut world, seed);
    world.unloads
}

fn run_in(world: &mut World, seed: u64) {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    // 平常两轮，专门跑一段种子时四轮。 / Two rounds usually, four when running a range of seeds.
    let rounds = if std::env::var_os("UNLOAD_SEEDS").is_some() {
        4
    } else {
        2
    };
    for _ in 0..rounds {
        for _ in 0..90 {
            world.step(&mut rng);
        }
        // 静一阵：该存的都存下，再卸载、停服时大多不用写。
        // A quiet spell: what is due gets saved, so most of what follows needs no write.
        world.disturb_writes(0, false);
        world.save(SaveCommand::SaveOn);
        world.command("worldborder set 59999968");
        world.ticks(230);
        world.check_settled();
        world.command("gamerule random_tick_speed 0");
        for (x, z) in CHUNKS {
            world.force(ChunkPos::new(x, z), false);
        }
        world.ticks(12);
        for _ in 0..20 {
            world.single_edit(&mut rng);
        }
        world.restart();
    }
}

/// 存好以后没改过的：卸载、重新加载、停服都不写，有实体的只写实体；改过一格的照写。
/// Saved and unchanged since: unload, reload and shutdown write nothing, or only the entities
/// where there are any. One edited block is written.
#[test]
fn unchanged_chunks_are_not_written_again() {
    for drive in [(0, 0), (2, 2)] {
        let tmp = D6TempDir::new(&format!("unchanged-{}", drive.0));
        let mut world = World::new(&tmp.0, DimId::Overworld, drive, 0, false);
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

/// 三种驱动各跑一个种子，一个维度一种；`UNLOAD_SEEDS=起-止` 跑一段种子，改这里的代码时用。
/// One seed per drive, each in another dimension; `UNLOAD_SEEDS=from-to` runs a range of seeds
/// in every dimension, for work on this code.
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
            let dim = DimId::ALL[(seed as usize + index * usize::from(range.is_some()) + 2) % 3];
            println!("种子 {seed}，{dim}，{drive:?}");
            let unloads = run(seed, dim, drive, 0, false);
            assert!(unloads.whole > 0, "{unloads:?}");
            skipped += unloads.nothing + unloads.entities;
        }
    }
    assert!(skipped > 30, "没改过的要真的省下来：{skipped}");
}

/// 装着插件，把插件接口里各种写入混进随机操作：没漏一处标记，停服重开以后盘上都有。
/// With plugins, their writes mixed into the random edits: none misses its mark, and the disk has
/// everything after a restart.
#[test]
fn random_plugin_writes_survive_unloads_and_restarts() {
    let range = std::env::var("UNLOAD_SEEDS").ok().and_then(|range| {
        let (from, to) = range.split_once('-')?;
        Some((from.parse::<u64>().ok()?, to.parse::<u64>().ok()?))
    });
    let mut written = [0; PLUGIN_WRITES as usize];
    for (index, drive) in [(0, 0), (2, 0), (2, 2)].into_iter().enumerate() {
        let (from, to) = range.unwrap_or((index as u64 + 1, index as u64 + 1));
        for seed in from..=to {
            let dim = DimId::ALL[(seed as usize + 2) % 3];
            println!("种子 {seed}，{dim}，{drive:?}");
            let tmp = D6TempDir::new(&format!("unload-plugin-{dim}-{seed}"));
            let mut world = World::new(&tmp.0, dim, drive, 0, false);
            world.plugins = true;
            world.set_up();
            run_in(&mut world, seed);
            for (all, one) in written.iter_mut().zip(world.written) {
                *all += one;
            }
        }
    }
    assert!(
        written.iter().all(|&count| count > 0),
        "都要做成过：{written:?}"
    );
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
            let result =
                std::panic::catch_unwind(|| run(seed, DimId::Overworld, (0, 0), missed, trusting));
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
            ("方块和光照", miss::BLOCKS, false, 1),
            ("上层内容", miss::CONTENT | miss::TOUCHED, false, 1),
            ("自然生长", miss::GROWTH | miss::TOUCHED, false, 3),
            ("计划刻", miss::BLOCK_TICKS, false, 1),
            ("方块实体", miss::BLOCK_ENTITIES, false, 1),
            ("兴趣点", miss::POI, false, 2),
            ("实体", miss::ENTITIES, false, 4),
            ("写失败和在途的写", 0, true, 1),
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

/// 目录里每个文件的内容。 / Every file in the folder with its content.
fn files(root: &std::path::Path) -> std::collections::BTreeMap<std::path::PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    let mut folders = vec![root.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    files
}

/// 开着服备份：复制期间照样改、照样要卸载，盘上一个字节都不动；放开以后那些改动一个都不漏。
/// An online backup: edits and unloads go on while the files are copied and not a byte on disk
/// changes. Once it is over, none of those edits is missing.
#[test]
fn edits_and_unloads_during_a_backup_reach_the_disk_afterwards() {
    use crate::save_session::{BackupHold, BackupRequest};
    use std::sync::{Arc, mpsc::channel};

    let mut quiet = 0;
    for seed in 1..=4 {
        let temp = D6TempDir::new(&format!("backup-unload-{seed}"));
        let mut world = World::new(&temp.0, DimId::Overworld, (0, 0), 0, true);
        let mut rng = Rng(seed * 0x9e37_79b9);
        for _ in 0..6 {
            for _ in 0..25 {
                world.step(&mut rng);
            }
            world.disturb_writes(0, false);
            world.save(SaveCommand::SaveOn);
            world.ticks(2);
            let hold = Arc::new(BackupHold::default());
            let (ready, saved) = channel();
            world.server.world.begin_backup(BackupRequest {
                hold: Arc::clone(&hold),
                ready: Box::new(move |ok| ready.send(ok).unwrap()),
            });
            let ok = (0..2000).find_map(|_| {
                world.ticks(1);
                std::thread::sleep(std::time::Duration::from_millis(1));
                saved.try_recv().ok()
            });
            assert_eq!(ok, Some(true));
            let before = files(&temp.0);
            for _ in 0..25 {
                world.step(&mut rng);
                world.host().flush_io();
                // 随机操作里有强制存盘，它让备份作废。 / Forced saves among the steps void it.
                if hold.broken() {
                    break;
                }
                quiet += 1;
                assert!(files(&temp.0) == before, "备份还算数，盘上却变了");
            }
            hold.release();
            world.disturb_writes(0, false);
            world.ticks(20);
            world.check_settled();
        }
        world.restart();
    }
    assert!(quiet > 100, "大多时候备份没被打断：{quiet}");
}
