//! 含远端群系的旧档按需读取，缺失定义时保住原区块。
//! Load a distant biome palette on demand and protect its bytes when a key is missing.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_nbt::{Accounter, Compression, Tag, decompress, read_named, write_named};
use mc_bamboo_storage::{
    anvil::{RegionCompression, RegionFile, RegionPos},
    world_dir::WorldDir,
};

use super::tests::{D6TempDir, Harness};

const LAST: ChunkPos = ChunkPos::new(32031, 32031);

fn field_mut<'a>(fields: &'a mut [(String, Tag)], key: &str) -> &'a mut Tag {
    &mut fields.iter_mut().find(|(name, _)| name == key).unwrap().1
}

fn region_fixture(root: &Path, missing: bool) -> std::path::PathBuf {
    let dir = WorldDir::new(root).region_dir(DimId::Overworld);
    let path = dir.join(RegionPos::of(LAST).file_name());
    let mut disk = RegionFile::open(&path, &dir, RegionCompression::Zlib).unwrap();
    let bytes = decompress(
        include_bytes!("../../tests/fixtures/registry-palette.nbt.zlib"),
        Compression::Zlib,
    )
    .unwrap();
    let (_, entries) = read_named(&bytes, Accounter::unlimited()).unwrap();
    let mut root = Tag::Compound(entries);
    for slot in 0..1024 {
        let pos = ChunkPos::new(32000 + slot % 32, 32000 + slot / 32);
        let Tag::Compound(entries) = &mut root else {
            unreachable!()
        };
        *field_mut(entries, "xPos") = Tag::Int(pos.x);
        *field_mut(entries, "zPos") = Tag::Int(pos.z);
        if missing && pos == LAST {
            let Tag::List(sections) = field_mut(entries, "sections") else {
                unreachable!()
            };
            let palette = sections
                .iter_mut()
                .find_map(|section| {
                    let Tag::Compound(section) = section else {
                        return None;
                    };
                    let (_, Tag::Compound(biomes)) =
                        section.iter_mut().find(|(name, _)| name == "biomes")?
                    else {
                        return None;
                    };
                    let Tag::List(palette) = field_mut(biomes, "palette") else {
                        return None;
                    };
                    palette.iter_mut().find(
                        |entry| matches!(entry, Tag::String(name) if name == "minecraft:plains"),
                    )
                })
                .unwrap();
            *palette = Tag::String("probe:lost_biome".into());
        }
        let mut bytes = Vec::new();
        write_named("", &root, &mut bytes);
        disk.write(pos, Some(&bytes), 0).unwrap();
    }
    disk.sync().unwrap();
    path
}

fn reopen(missing: bool, parallel: bool, load_prefix: bool) {
    let tmp = D6TempDir::new("registry-palette");
    let mut initial = Harness::new_loaded_with_save(2, &tmp.0);
    initial.shut_down();
    drop(initial);
    let path = region_fixture(&tmp.0, missing);
    let initial = fs::read(&path).unwrap();
    let mut server = if parallel {
        Harness::new_islands_hybrid_with_save(2, &tmp.0, 2, 2, true)
    } else {
        Harness::new_loaded_with_save_threads_and_drive(
            2,
            &tmp.0,
            0,
            crate::island::IslandDrive::Lockstep,
        )
    };
    assert!(server.world.master.startup_error.is_none());
    assert!(server.world.tick().is_continue());
    if load_prefix {
        let positions: Vec<_> = (0..1023)
            .map(|slot| ChunkPos::new(32000 + slot % 32, 32000 + slot / 32))
            .collect();
        for batch in positions.chunks(64) {
            server.world.load_chunks_unpaced(batch, 33);
            let start = Instant::now();
            while batch.iter().any(|&pos| !server.world.is_chunk_loaded(pos)) {
                assert!(server.world.tick().is_continue());
                assert!(start.elapsed() < Duration::from_secs(120));
                std::thread::yield_now();
            }
            // 没改过的卸载时不写，每个都改一格。 / Unchanged chunks are not written: edit each.
            for &pos in batch {
                let id = server.world.islands.island_of_chunk(pos).expect("已加载");
                let region = &mut server.world.islands.get_mut(id).expect("停放着").region;
                let block = mc_bamboo_core::BlockPos::new(pos.x * 16 + 5, 90, pos.z * 16 + 5);
                region
                    .chunks
                    .set_block(block, mc_bamboo_data::blocks::STONE);
            }
            server.world.apply_ticket_ops(batch.iter().map(|&pos| {
                mc_bamboo_world::director::TicketOp::Remove {
                    ty: mc_bamboo_world::ticket::TicketType::PlayerLoading,
                    pos,
                    level: 33,
                }
            }));
        }
        let start = Instant::now();
        while positions
            .iter()
            .any(|&pos| server.world.is_chunk_loaded(pos))
        {
            assert!(server.world.tick().is_continue());
            assert!(start.elapsed() < Duration::from_secs(120));
        }
        // 健康区块正常卸载写盘，等这 1023 次保存完成，再记录故障前的整份区域文件。
        // Let all 1023 healthy unloads reach disk before capturing the region at the fault boundary.
        server
            .world
            .run_or_hold(Box::new(|world| world.save_all(true, crate::PlayerId(0))));
        let mut times = [0; 4096];
        loop {
            use std::io::{Read, Seek, SeekFrom};
            assert!(server.world.tick().is_continue());
            let mut file = fs::File::open(&path).unwrap();
            file.seek(SeekFrom::Start(4096)).unwrap();
            file.read_exact(&mut times).unwrap();
            if times
                .as_chunks::<4>()
                .0
                .iter()
                .take(1023)
                .all(|time| *time != [0, 0, 0, 0])
                && !server.world.master.host.is_placeholder()
                && server.world.master.host.parked_count() == 0
                && server.world.master.host.save_queue.is_empty()
                && server.world.master.pending_save_success.is_empty()
            {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(120));
            std::thread::yield_now();
        }
        assert!(!server.world.is_chunk_loaded(LAST));
    }
    let before_fault = fs::read(&path).unwrap();
    if load_prefix {
        // 位置、时间、压缩扇区在整个运行期间均须保持原样。
        // Check the location, timestamp, and compressed sectors across the entire run.
        let offset = u32::from_be_bytes(initial[4092..4096].try_into().unwrap());
        let start = (offset >> 8) as usize * 4096;
        let end = start + (offset & 255) as usize * 4096;
        assert_eq!(initial[4092..4096], before_fault[4092..4096]);
        assert_eq!(initial[8188..8192], before_fault[8188..8192]);
        assert_eq!(initial[start..end], before_fault[start..end]);
    } else {
        assert!(initial == before_fault);
    }
    server.world.load_chunks_unpaced(&[LAST], 33);
    let start = Instant::now();
    loop {
        if server.world.tick().is_break() {
            assert!(missing);
            assert!(
                fs::read(&path).unwrap() == before_fault,
                "region changed during shutdown"
            );
            break;
        }
        if server.world.is_chunk_loaded(LAST) {
            assert!(!missing);
            server.shut_down();
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(120));
        std::thread::yield_now();
    }
}

#[test]
fn distant_palette_in_lockstep() {
    reopen(true, false, true);
    reopen(true, false, false);
    reopen(false, false, false);
}

#[test]
fn distant_palette_on_parallel_islands() {
    reopen(true, true, true);
    reopen(true, true, false);
    reopen(false, true, false);
}
