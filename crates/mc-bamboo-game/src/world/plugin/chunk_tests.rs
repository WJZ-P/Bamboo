//! 后台读区块、丢掉区块重新生成。
//! Reading chunks in the background and discarding them to be generated again.
use super::{
    super::{datapack_tests::WorldDir, tests::Harness},
    region_tests::{At, COPIES, Chunk, JOBS, Job, Seen, Stage, turn},
    *,
};
use bamboo_plugin::{Status, abi};
use mc_bamboo_blocks::entity::{Entity, EntityKind, PrimedTnt};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::item::ItemStack;

/// 离 Alice 很远、没人看的一块。 / A chunk far from Alice that nobody watches.
const FAR: ChunkPos = ChunkPos { x: 60, z: 7 };
const CHEST: BlockPos = BlockPos {
    x: 60 * 16 + 5,
    y: 40,
    z: 7 * 16 + 9,
};

impl Stage {
    fn copy(&mut self, id: u64) -> Option<Chunk> {
        self.until("读好", |_| COPIES.lock().unwrap().contains_key(&id));
        COPIES.lock().unwrap().remove(&id).unwrap()
    }

    fn read(&mut self, at: At, pos: ChunkPos, flags: u32) -> Option<Chunk> {
        let asked = self.ask(at, move |api, _| api.read_chunk(0, pos.x, pos.z, flags, 77));
        assert_eq!(asked, Ok(()));
        self.copy(77)
    }

    /// 加载 [`FAR`]，返回票。 / Load [`FAR`] and return the ticket.
    fn hold_far(&mut self) -> u64 {
        let ticket = self.ask(At::Global, |api, _| {
            api.acquire_chunk_ticket_at(0, FAR.x, FAR.z, 0, abi::TICKET_LOAD, false)
        });
        self.until("远处加载好", |h| {
            h.world.islands.island_of_chunk(FAR).is_some()
        });
        ticket.unwrap()
    }

    fn region_at(&mut self, pos: ChunkPos) -> &mut Region {
        let home = self.h.world.islands.island_of_chunk(pos).unwrap();
        &mut self.h.world.islands.get_mut(home).unwrap().region
    }

    /// 放一箱钻石、一个点着的 TNT、一格金块。 / A chest of diamonds, a primed TNT and a gold block.
    fn furnish(&mut self) {
        let region = self.region_at(FAR);
        region.chunks.set_block(CHEST, blocks::CHEST);
        region
            .chunks
            .set_block(CHEST.offset(0, 1, 0), blocks::GOLD_BLOCK);
        let mut chest =
            crate::container::ContainerEntry::new(crate::container::ContainerKind::Chest);
        chest.slots[3] = ItemStack::new(mc_bamboo_data::items::DIAMOND, 7);
        region.containers.insert(CHEST, chest);
        let at = Vec3::new(f64::from(CHEST.x), 60.0, f64::from(CHEST.z));
        let tnt = EntityKind::Tnt(PrimedTnt::new());
        region.entities.spawn(Entity::new(tnt, at));
        region.dirty.mark(FAR);
    }

    fn release(&mut self, ticket: u64) {
        self.ask(At::Global, move |api, _| api.release_chunk_ticket(ticket))
            .unwrap();
    }

    /// 放手，等 [`FAR`] 卸载、写完，只剩盘上那份。
    /// Let go and wait until [`FAR`] is unloaded and written, leaving only the stored copy.
    fn store(&mut self, ticket: u64) {
        self.release(ticket);
        self.until("卸载", |h| h.world.islands.island_of_chunk(FAR).is_none());
        self.until("写完", |h| {
            h.world.islands.island_of_chunk(FAR).is_none()
                && !h.world.master.host.is_parked(FAR)
                && h.world.master.host.io().unwrap().has_chunk(FAR)
        });
    }

    fn regenerate(&mut self, pos: ChunkPos, id: u64) {
        let asked = self.ask(At::Here, move |api, _| {
            api.regenerate_chunk(0, pos.x, pos.z, id)
        });
        assert_eq!(asked, Ok(()));
    }

    fn reading(&self) -> u32 {
        self.h.world.plugins.as_ref().unwrap().reads.of(0)
    }
}

/// 存过一趟，方块实体的键换了先后，内容一样。
/// Saving reorders the keys of a block entity; the contents are the same.
fn in_order(mut chunk: Chunk) -> Chunk {
    for (_, _, data) in &mut chunk.block_entities {
        if let bamboo_plugin::Tag::Compound(keys) = data {
            keys.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        }
    }
    chunk
}

fn saved(name: &str, threads: usize) -> (WorldDir, Stage) {
    let dir = WorldDir::new(&format!("chunks-{name}-{threads}"));
    let stage = Stage::on(
        Harness::new_islands_with_save(2, dir.root(), threads),
        turn(),
    );
    (dir, stage)
}

#[test]
fn a_loaded_chunk_is_copied_as_it_is_at_the_call() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        for at in [At::Here, At::Everywhere, At::Global, At::Chunk(0, 0)] {
            let (block, info) = s.ask(at, |api, _| {
                let block = api.parse_state("minecraft:gold_block").unwrap();
                let spot = abi::BlockPos { x: 3, y: 70, z: 4 };
                let write = |state| {
                    let cells = [abi::BlockWrite::new(spot, state)];
                    let _ = api.write_blocks(0, &cells, 0);
                };
                write(block);
                assert_eq!(api.read_chunk(0, 0, 0, 0, 5), Ok(()));
                // 抄的是调用那一刻的，后面改的不在里面。
                // The copy is of the moment of the call; later changes are not in it.
                write(0);
                assert_eq!(api.read_chunk(9, 0, 0, 0, 5), Err(Status::NOT_FOUND));
                assert_eq!(api.read_chunk(0, i32::MAX, 0, 0, 5), Err(Status::INVALID));
                assert_eq!(api.read_chunk(0, 0, 0, 8, 5), Err(Status::INVALID));
                (block, api.dimension_info(0).unwrap())
            });
            let chunk = s.copy(5).unwrap();
            assert_eq!(chunk.at, (0, 0));
            assert_eq!(chunk.blocks.len() as u32, info.height as u32 * 256);
            // 主控上写不了方块，那里抄的是没改过的。 / The master cannot write; its copy has none.
            let written = !matches!(at, At::Global);
            assert_eq!(chunk.block(3, 70, 4) == block, written);
            let region = s.region_at(ChunkPos::new(0, 0));
            for (x, y, z) in [(0, -64, 0), (9, -61, 3), (15, -60, 15), (3, 100, 4)] {
                let state = region.chunks.block(BlockPos::new(x, y, z)).unwrap();
                assert_eq!(chunk.block(x, y, z), u64::from(state));
            }
            assert_eq!(chunk.heights[(3 * 256 + 255) as usize], -60);
        }
        assert_eq!(s.reading(), 0);
    }
}

/// 加载着、停放着等写盘、只在盘上，三处读到的一样，方块实体的内容和实体数也一样。
/// Loaded, parked until written, or only on disk: all three read the same, block entity contents
/// and entity count included.
#[test]
fn loaded_parked_and_stored_copies_agree() {
    for threads in [0, 2] {
        let (_dir, mut s) = saved("agree", threads);
        assert_eq!(s.read(At::Here, FAR, 0), None, "没加载，也没让读盘");
        assert_eq!(s.read(At::Here, FAR, abi::READ_FROM_DISK), None);
        let ticket = s.hold_far();
        s.furnish();
        let loaded = s.read(At::Chunk(FAR.x, FAR.z), FAR, 0).unwrap();
        assert_eq!(s.read(At::Here, FAR, 0).as_ref(), Some(&loaded));
        assert_eq!(
            loaded.block(CHEST.x, 41, CHEST.z),
            u64::from(blocks::GOLD_BLOCK)
        );
        assert_eq!(loaded.entities, 1);
        let [(at, _, chest)] = &loaded.block_entities[..] else {
            panic!("{:?}", loaded.block_entities)
        };
        assert_eq!((at.x, at.y, at.z), (CHEST.x, CHEST.y, CHEST.z));
        let api = s.ask(At::Chunk(FAR.x, FAR.z), |api, _| {
            let pos = abi::BlockPos {
                x: CHEST.x,
                y: CHEST.y,
                z: CHEST.z,
            };
            api.read_block_entity(0, pos).unwrap()
        });
        // 两边各有各的 NBT 类型，写出来一样就是一样。
        // Each side has its own NBT type; they are equal when they print alike.
        let quota = mc_bamboo_nbt::Accounter::with_depth(1 << 24, 512);
        let api = mc_bamboo_nbt::Reader::new(&api, quota).tag().unwrap();
        assert_eq!(format!("{chest:?}"), format!("{api:?}"));

        // 按住写盘，盒子就一直停放着。 / Holding the writes keeps the box parked.
        s.h.world.master.host.hold_paced_writes(true);
        s.release(ticket);
        s.until("停放", |h| h.world.master.host.is_parked(FAR));
        assert_eq!(s.read(At::Here, FAR, 0).as_ref(), Some(&loaded));
        s.h.world.master.host.hold_paced_writes(false);
        s.until("写完", |h| !h.world.master.host.is_parked(FAR));
        assert_eq!(s.read(At::Here, FAR, 0), None);
        for flags in [abi::READ_FROM_DISK, abi::READ_GENERATE] {
            let stored = s.read(At::Here, FAR, flags).unwrap();
            assert_eq!(in_order(stored), in_order(loaded.clone()));
        }
        assert!(
            s.h.world.islands.island_of_chunk(FAR).is_none(),
            "没放进世界"
        );
        assert_eq!(s.reading(), 0);
        s.h.shut_down();
    }
}

/// 岛在跑的时候问别的岛：在外面的等它回来再抄。
/// Asking for a chunk of another island while it runs waits for it.
#[test]
fn a_chunk_of_another_island_is_copied_between_its_ticks() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        let bob = s.far("Bob", 408.5);
        assert_ne!(
            s.h.world.islands.island_of_player(bob.id),
            s.h.world.islands.island_of_player(s.alice.id)
        );
        let other = ChunkPos::new(25, 0);
        for at in [At::Here, At::Global, At::Chunk(25, 0)] {
            let chunk = s.read(at, other, 0).unwrap();
            assert_eq!(chunk.at, (25, 0));
        }
    }
}

/// 别的岛上满是方块实体的一块，一口气要 256 份：分几刻抄，一份不少，全服不会停在那里等。
/// 256 copies at once of a chunk full of block entities on another island: spread over several
/// ticks with none missing, so the server does not stop for them.
#[test]
fn many_expensive_copies_are_spread_over_ticks() {
    let mut s = Stage::new(0);
    let _bob = s.far("Bob", 408.5);
    let full = ChunkPos::new(25, 0);
    let region = s.region_at(full);
    for i in 0..4096 {
        let at = BlockPos::new(25 * 16 + (i & 15), 60 + (i >> 8), i >> 4 & 15);
        region.chunks.set_block(at, blocks::CHEST);
    }
    s.ask(At::Global, |api, _| {
        for id in 0..256 {
            api.read_chunk(0, 25, 0, 0, 6000 + id).unwrap();
        }
    });
    let mut left = vec![256];
    s.until("抄完", |h| {
        left.push(h.world.plugin_tickets.chunks.reads.len());
        left.len() > 3 && left.ends_with(&[0])
    });
    let most = left.windows(2).map(|w| w[0].saturating_sub(w[1])).max();
    assert!((1..=8).contains(&most.unwrap()), "{left:?}");
    for id in 0..256 {
        assert_eq!(s.copy(6000 + id).unwrap().block_entities.len(), 4096);
    }
    assert_eq!(s.reading(), 0);
}

#[test]
fn a_damaged_chunk_reads_as_missing_and_stays_on_disk() {
    let (dir, mut s) = saved("damaged", 0);
    let ticket = s.hold_far();
    s.furnish();
    s.release(ticket);
    s.until("写完", |h| {
        h.world.islands.island_of_chunk(FAR).is_none()
            && !h.world.master.host.is_parked(FAR)
            && h.world.master.host.io().unwrap().has_chunk(FAR)
    });
    s.h.shut_down();
    drop(s);
    let file = mc_bamboo_storage::world_dir::WorldDir::new(dir.root())
        .region_dir(DimId::Overworld)
        .join("r.1.0.mca");
    let mut bytes = std::fs::read(&file).unwrap();
    let entry = ((FAR.x & 31) + (FAR.z & 31) * 32) as usize * 4;
    let sector = u32::from_be_bytes([0, bytes[entry], bytes[entry + 1], bytes[entry + 2]]);
    let from = sector as usize * 4096 + 40;
    bytes[from..from + 60].fill(0xEE);
    std::fs::write(&file, &bytes).unwrap();

    let mut s = Stage::on(Harness::new_islands_with_save(2, dir.root(), 0), turn());
    assert_eq!(s.read(At::Here, FAR, abi::READ_FROM_DISK), None);
    let plain = s.read(At::Here, FAR, abi::READ_GENERATE).unwrap();
    assert_eq!(plain.block(CHEST.x, 41, CHEST.z), 0, "重新生成的那份里没有");
    assert_eq!(std::fs::read(&file).unwrap(), bytes, "盘上一个字节不动");
    s.h.shut_down();
}

#[test]
fn a_plugin_reads_256_chunks_at_once() {
    let mut s = Stage::new(0);
    let answers = s.ask(At::Here, |api, _| {
        (0..257)
            .map(|id| api.read_chunk(0, 0, 0, 0, 1000 + id))
            .collect::<Vec<_>>()
    });
    // 前面的可能已经读完、腾出位置，所以最后一次成不成都行；拒绝时名额不能漏。
    // Earlier ones may have finished and made room, so the last may pass; places must not leak.
    assert_eq!(answers[..256], [Ok(()); 256]);
    for (id, answer) in answers.iter().enumerate() {
        if answer.is_ok() {
            assert!(s.copy(1000 + id as u64).is_some());
        }
    }
    s.until("都还了", |h| {
        let session = h.world.plugins.as_ref().unwrap();
        session.reads.of(0) == 0
    });
    // 排不出去的一直占着：全在等主控时第 257 块不收。
    // Reads waiting for the master keep their places, so the 257th is refused.
    let last = s.ask(At::Here, |api, _| {
        for id in 0..256 {
            api.read_chunk(0, 500, id, 0, 2000 + id as u64).unwrap();
        }
        api.read_chunk(0, 500, 0, 0, 3)
    });
    assert_eq!(last, Err(Status::REFUSED));
    for id in 0..256 {
        assert_eq!(s.copy(2000 + id), None);
    }
    assert_eq!(s.reading(), 0);
}

#[test]
fn a_disabled_plugin_hears_nothing_more_and_owes_nothing() {
    for shut in [false, true] {
        let (_dir, mut s) = saved("disabled", 0);
        let fall: Job = Box::new(move |api, _| {
            for id in 0..100 {
                let flags = abi::READ_GENERATE;
                api.read_chunk(0, 300 + id, 0, flags, 4000 + id as u64)
                    .unwrap();
                api.regenerate_chunk(0, 300 + id, 0, 5000 + id as u64)
                    .unwrap();
            }
            assert!(shut, "on purpose");
        });
        JOBS.lock().unwrap().insert(9, fall);
        s.h.request(&s.alice, PlayRequest::unsigned_command("job 9 here"));
        s.ticks(1);
        if shut {
            s.h.shut_down();
            let seen = s.take();
            for id in 5000..5100 {
                let end = |seen: &&Seen| {
                    matches!(seen, Seen::Task(at) if *at == id)
                        || **seen == Seen::Retired(id, abi::RETIRED_STOPPING)
                };
                assert_eq!(seen.iter().filter(end).count(), 1, "{id}");
            }
        } else {
            s.ticks(20);
            assert_eq!(s.take(), []);
            assert!(COPIES.lock().unwrap().is_empty());
            assert!(s.h.world.plugin_tickets.chunks.is_empty());
            s.h.shut_down();
        }
        assert_eq!(s.reading(), 0);
    }
}

#[test]
fn an_unwatched_chunk_is_discarded_everywhere_and_generates_anew() {
    for threads in [0, 2] {
        for stored in [true, false] {
            let name = format!("regenerate-{stored}");
            let (_dir, mut s) = if stored {
                let (dir, s) = saved(&name, threads);
                (Some(dir), s)
            } else {
                (None, Stage::new(threads))
            };
            let ticket = s.hold_far();
            let plain = s.read(At::Here, FAR, 0).unwrap();
            s.furnish();
            // 有票：不办，原样。 / A ticket refuses it and nothing changes.
            s.regenerate(FAR, 1);
            s.until_seen(Seen::Retired(1, abi::RETIRED_REFUSED));
            assert_eq!(s.read(At::Here, FAR, 0).unwrap().entities, 1);

            // 刚放手、还在岛上逗留：等它卸载、写完再丢。
            // Just let go and still lingering: it waits for the unload and the write.
            // 写盘按住时一直不动手，不然晚到的写会把旧的带回来。
            // It does nothing while the write is held, or the late write would bring the old one back.
            s.h.world.master.host.hold_paced_writes(stored);
            s.release(ticket);
            s.regenerate(FAR, 2);
            if stored {
                s.until("停放", |h| h.world.master.host.is_parked(FAR));
                s.ticks(5);
                assert!(!s.take().contains(&Seen::Task(2)));
                s.h.world.master.host.hold_paced_writes(false);
            }
            s.until_seen(Seen::Task(2));
            assert!(s.h.world.islands.island_of_chunk(FAR).is_none());
            assert!(!s.h.world.master.host.is_parked(FAR));
            if stored {
                assert!(!s.h.world.master.host.io().unwrap().has_chunk(FAR));
            }
            assert_eq!(s.read(At::Here, FAR, abi::READ_FROM_DISK), None);
            let made = s.read(At::Here, FAR, abi::READ_GENERATE).unwrap();
            assert_eq!(made, plain);

            s.hold_far();
            assert_eq!(s.read(At::Here, FAR, 0).unwrap(), plain, "箱子和实体都没了");
            s.h.shut_down();
        }
    }
}

/// 丢掉以前记着的「盘上就是这一份」不能再算数。重新生成的一块动过又放回原样，内容和生成的一样，
/// 卸载时照样写盘，再读回来也是它；一点没动过的按老规矩不写，盘上没有，读的时候照种子生成。
/// What the disk was known to hold before a discard no longer counts. A chunk generated anew, changed
/// and put back holds what was generated and is still written on unload and read back as such. One
/// nobody touched is not written, as ever: the disk has none and reading generates it.
#[test]
fn a_chunk_generated_after_a_discard_is_stored_again() {
    for threads in [0, 2] {
        let (_dir, mut s) = saved("again", threads);
        let ticket = s.hold_far();
        let plain = s.read(At::Here, FAR, 0).unwrap();
        s.furnish();
        s.store(ticket);
        // 读回来又没改，这次卸载不写方块。 / Read back unchanged: this unload writes no blocks.
        let ticket = s.hold_far();
        s.store(ticket);
        s.regenerate(FAR, 1);
        s.until_seen(Seen::Task(1));
        let ticket = s.hold_far();
        s.release(ticket);
        s.until("卸载", |h| {
            h.world.islands.island_of_chunk(FAR).is_none() && !h.world.master.host.is_parked(FAR)
        });
        assert_eq!(s.read(At::Here, FAR, abi::READ_FROM_DISK), None);
        let made = s.read(At::Here, FAR, abi::READ_GENERATE).unwrap();
        assert_eq!(made, plain);

        for touched in [true, false] {
            let ticket = s.hold_far();
            if touched {
                let region = s.region_at(FAR);
                region.chunks.set_block(CHEST, blocks::GOLD_BLOCK);
                region.chunks.set_block(CHEST, blocks::AIR);
                region.dirty.mark(FAR);
            }
            s.store(ticket);
            let stored = s.read(At::Here, FAR, abi::READ_FROM_DISK).unwrap();
            assert_eq!(in_order(stored), plain);
        }
        s.h.shut_down();
    }
}

/// 区块刚从盘上读出来，插件只改一样就放手：每一样都要写回去，不能当成没改过。
/// A chunk just read from disk in which a plugin changes a single thing: each kind of change is
/// written back rather than taken for unchanged.
#[test]
fn whatever_a_plugin_changes_is_stored_on_unload() {
    use bamboo_plugin::{DataTarget, PersistentKey};
    const NUMBER: PersistentKey<i32> = PersistentKey::new("number");
    const CELL: abi::BlockPos = abi::BlockPos {
        x: CHEST.x,
        y: CHEST.y,
        z: CHEST.z,
    };
    const AREA: abi::Area = abi::Area {
        dimension: 0,
        min: abi::BlockPos {
            x: FAR.x * 16,
            y: 80,
            z: FAR.z * 16,
        },
        max: abi::BlockPos {
            x: FAR.x * 16 + 16,
            y: 96,
            z: FAR.z * 16 + 16,
        },
    };
    let here = At::Chunk(FAR.x, FAR.z);
    for threads in [0, 2] {
        let (_dir, mut s) = saved("changed", threads);
        let ticket = s.hold_far();
        s.furnish();
        s.store(ticket);
        for kind in 0..5 {
            let tnt = |s: &mut Stage| {
                let entities = s.region_at(FAR).entities.snapshot_chunk(FAR).unwrap();
                crate::plugin::handle(PlayerId(entities.rows()[0].public.uid))
            };
            let target = move |tnt| match kind {
                2 => DataTarget::chunk(0, FAR.x, FAR.z),
                3 => DataTarget::block_entity(0, CELL),
                _ => DataTarget::entity(tnt),
            };
            let ticket = s.hold_far();
            let id = tnt(&mut s);
            s.ask(here, move |api, _| match kind {
                0 => {
                    let gold = api.parse_state("minecraft:gold_block").unwrap();
                    let changed = api.fill_blocks(AREA, gold, &[], abi::EDIT_QUIET);
                    assert_eq!(changed, Ok(4096));
                }
                1 => assert_eq!(api.set_biome(AREA, 5), Ok(64)),
                _ => NUMBER.set(api, target(id), &31).unwrap(),
            });
            s.store(ticket);
            let ticket = s.hold_far();
            let id = tnt(&mut s);
            s.ask(here, move |api, _| match kind {
                0 => {
                    let gold = api.parse_state("minecraft:gold_block").unwrap();
                    assert_eq!(api.read_block(0, AREA.min), Ok(gold));
                }
                1 => {
                    // 避开边上：读的是官方掺了噪声的那种。 / Away from the edge, where vanilla's reading is fuzzed.
                    let abi::BlockPos { x, y, z } = AREA.min;
                    let middle = abi::BlockPos {
                        x: x + 8,
                        y: y + 8,
                        z: z + 8,
                    };
                    assert_eq!(api.biome(0, middle), Ok(5));
                }
                _ => assert_eq!(NUMBER.get(api, target(id)), Ok(Some(31))),
            });
            s.store(ticket);
        }
        s.h.shut_down();
    }
}

#[test]
fn a_chunk_someone_stands_near_is_kept() {
    for threads in [0, 2] {
        let mut s = Stage::new(threads);
        for (id, pos) in [(1, ChunkPos::new(0, 0)), (2, ChunkPos::new(2, 1))] {
            s.regenerate(pos, id);
            s.until_seen(Seen::Retired(id, abi::RETIRED_REFUSED));
        }
    }
}

/// 停了存盘（`/save-off`、备份）就不动盘，等得太久算超时；丢不成的原样留着。
/// With saving off (`/save-off`, a backup) the disk is left alone and waiting too long times out;
/// what cannot be discarded stays as it was.
#[test]
fn a_chunk_that_cannot_be_discarded_stays_as_it_was() {
    let (_dir, mut s) = saved("kept", 0);
    let ticket = s.hold_far();
    s.furnish();
    let before = s.read(At::Here, FAR, 0).unwrap();
    s.release(ticket);
    s.until("写完", |h| {
        h.world.islands.island_of_chunk(FAR).is_none() && !h.world.master.host.is_parked(FAR)
    });
    s.h.world.master.save.as_mut().unwrap().set_auto_save(false);
    s.regenerate(FAR, 1);
    s.ticks(chunks::SETTLING as usize + 2);
    assert_eq!(s.take(), [Seen::Retired(1, abi::RETIRED_TIMEOUT)]);
    s.h.world.master.save.as_mut().unwrap().set_auto_save(true);

    // IO 线程说不行。 / The IO thread refuses.
    s.h.world.master.host.io().unwrap().protect_chunk(FAR);
    s.regenerate(FAR, 2);
    s.until_seen(Seen::Retired(2, abi::RETIRED_REFUSED));
    let after = s.read(At::Here, FAR, abi::READ_FROM_DISK);
    assert_eq!(after.map(in_order), Some(in_order(before)));
    s.h.shut_down();
}

/// 后台自己生成的，和正常加载时一步步生成的一样，下界也是。
/// Chunks generated in the background equal those the pipeline generates step by step, in the
/// nether too.
#[test]
fn a_chunk_generated_for_a_plugin_matches_the_pipeline() {
    use crate::{plugin::chunks::Copied, world_options::*};
    let (_inbox, receiver) = crate::inbound::channel();
    let config = WorldConfig {
        world_gen: WorldGenConfig {
            seed: 2026,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        },
        chunk_worker_threads: 2,
        island_dead_timeout: std::time::Duration::from_secs(300),
        ..WorldConfig::default()
    };
    let mut world = World::new(config, receiver);
    // 没有玩家，走满 1200 刻就会暂停；慢机器上那时还没生成完。
    // Without players the world pauses after 1200 ticks, before a slow machine is done generating.
    world.master.global.properties.pause_when_empty_seconds = 0;
    for (dim, pos) in [
        (DimId::Overworld, ChunkPos::new(5, -3)),
        (DimId::Overworld, ChunkPos::new(-20, 11)),
        (DimId::Nether, ChunkPos::new(2, 2)),
    ] {
        let add = TicketOp::Add {
            ty: TicketType::Plugin,
            pos,
            level: FULL_CHUNK_LEVEL,
        };
        world.apply_ticket_ops_in(dim, [add]);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while world.islands.island_of_chunk_in(dim, pos).is_none() {
            assert!(std::time::Instant::now() < deadline, "没加载出来");
            let _ = world.tick();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        let home = world.islands.island_of_chunk_in(dim, pos).unwrap();
        let region = &world.islands.get(home).unwrap().region;
        let loaded = Copied::from_region(region, pos).unwrap();
        let whole = world.master.host.get_mut(dim).unwrap().whole_chunk();
        let made = whole.generate(pos);
        let made = Copied::from_column(&made, pos);
        assert!(loaded.pack() == made.pack(), "{dim} {pos:?}");
    }
}

/// 一步步生成的世界里，邻居正按它的阶段记着账的一块也丢得掉：之后加载出来和从没动过一样，邻居不变。
/// In a world generated step by step, a chunk its neighbours only track a stage of can be discarded
/// too: loading it gives what was generated the first time, and the neighbours stay as they are.
#[test]
fn a_chunk_neighbours_depend_on_generates_the_same_after_a_discard() {
    use crate::{
        director_host::plugin::{Discard, Whereabouts},
        plugin::chunks::Copied,
        world_options::*,
    };
    let dir = WorldDir::new("chunks-neighbours");
    let (_inbox, receiver) = crate::inbound::channel();
    let config = WorldConfig {
        world_gen: WorldGenConfig {
            seed: 2026,
            level_type: LevelType::Normal,
            ..WorldGenConfig::default()
        },
        world_dir: Some(dir.root().to_path_buf()),
        chunk_worker_threads: 2,
        ..WorldConfig::default()
    };
    let mut world = World::new(config, receiver);
    // 没有玩家，走满 1200 刻就会暂停；慢机器上那时还没生成完。
    // Without players the world pauses after 1200 ticks, before a slow machine is done generating.
    world.master.global.properties.pause_when_empty_seconds = 0;
    let (at, beside) = (ChunkPos::new(40, -3), ChunkPos::new(41, -3));
    let ticket = |pos| (TicketType::Plugin, pos, FULL_CHUNK_LEVEL);
    let add = |(ty, pos, level)| TicketOp::Add { ty, pos, level };
    let remove = |(ty, pos, level)| TicketOp::Remove { ty, pos, level };
    let until = |world: &mut World, what: &str, ready: &dyn Fn(&World) -> bool| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
        while !ready(world) {
            assert!(std::time::Instant::now() < deadline, "等不到：{what}");
            let _ = world.tick();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    };
    let loaded = |world: &World, pos| world.islands.island_of_chunk(pos).is_some();
    let copy = |world: &World, pos| {
        let home = world.islands.island_of_chunk(pos).unwrap();
        let region = &world.islands.get(home).unwrap().region;
        Copied::from_region(region, pos).unwrap().pack()
    };
    let away = |world: &World, pos| {
        let host = &world.master.host;
        matches!(host.whereabouts(pos), Whereabouts::Away) && host.io().unwrap().has_chunk(pos)
    };

    world.apply_ticket_ops([add(ticket(at))]);
    until(&mut world, "第一次生成", &|w| loaded(w, at));
    let first = copy(&world, at);
    let home = world.islands.island_of_chunk(at).unwrap();
    let region = &mut world.islands.get_mut(home).unwrap().region;
    let mark = BlockPos::new(at.x * 16 + 3, 200, at.z * 16 + 3);
    region.chunks.set_block(mark, blocks::GOLD_BLOCK);
    region.dirty.mark(at);
    world.apply_ticket_ops([remove(ticket(at))]);
    until(&mut world, "存好卸载", &|w| away(w, at));

    // 只加载旁边那一块：这一块只剩一个阶段。 / With only its neighbour loaded it is a mere stage.
    world.apply_ticket_ops([add(ticket(beside))]);
    until(&mut world, "旁边加载", &|w| loaded(w, beside));
    let neighbour = copy(&world, beside);
    assert!(away(&world, at), "没跟着加载");
    let Discard::Sent(result) = world.master.host.discard_chunk(at) else {
        panic!("没人看的一块丢得掉")
    };
    assert_eq!(result.recv().unwrap(), Ok(()));
    world.master.host.forget_discarded(at);

    world.apply_ticket_ops([add(ticket(at))]);
    until(&mut world, "重新生成", &|w| loaded(w, at));
    assert!(copy(&world, at) == first, "和第一次生成的一样");
    assert!(copy(&world, beside) == neighbour, "邻居不变");
}

/// 岛上花多少（只算这条线程真在跑的时间），256 块多久到齐。
/// What the island spends, counting only the time its thread runs, and how long 256 chunks take.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "measurement"]
fn read_costs() {
    use mc_bamboo_world::chunk::bulk::has_block_entity;
    use std::time::Instant;
    fn spent() -> u64 {
        let mut now = libc::timespec {
            tv_sec: 0,
            tv_nsec: 0,
        };
        // SAFETY: 只往 `now` 里写。 / SAFETY: only writes to `now`.
        let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &raw mut now) };
        assert_eq!(status, 0);
        now.tv_sec as u64 * 1_000_000_000 + now.tv_nsec as u64
    }
    let mut s = Stage::new(0);
    let column = ChunkPos::new(0, 0);
    let mut state = 1u32;
    // 每轮先读，再把下一轮的方块铺上。八种可疑的沙子和沙砾带方块实体。
    // Each round reads, then lays the blocks of the next. The eight suspicious states of sand and
    // gravel carry block entities.
    let plain = (1..).filter(|&state| !has_block_entity(state));
    let plain: Vec<u32> = plain.take(300).collect();
    let mixed: Vec<u32> = (1..=300).collect();
    for (name, next) in [
        ("superflat", &plain[..16]),
        ("16 states", &plain),
        ("300 states", &mixed),
        ("2,600 block entities", &[1]),
    ] {
        let mut calls = Vec::new();
        let mut whole = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            let call = s.ask(At::Here, |api, _| {
                let start = spent();
                for id in 0..256 {
                    api.read_chunk(0, 0, 0, 0, id).unwrap();
                }
                spent() - start
            });
            s.until("读完", |_| COPIES.lock().unwrap().len() == 256);
            whole.push(start.elapsed());
            calls.push(call / 256);
            COPIES.lock().unwrap().clear();
        }
        calls.sort();
        whole.sort();
        println!("{name}: {} ns per call, {:?} for 256", calls[2], whole[2]);
        let region = s.region_at(column);
        for i in 0..98_304 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let pos = BlockPos::new(i & 15, (i >> 8) - 64, i >> 4 & 15);
            region
                .chunks
                .set_block(pos, next[(state >> 16) as usize % next.len()]);
        }
    }
    s.h.shut_down();
}
