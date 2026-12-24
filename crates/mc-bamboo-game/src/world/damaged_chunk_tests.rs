//! 盘上一个区块坏了一份：和官方一样，方块坏了实体还在，实体坏了方块还在；坏的那份在被盖掉之前
//! 留了副本。
//!
//! One part of a chunk on disk is damaged: as in vanilla, entities outlive damaged blocks and
//! blocks outlive damaged entities, and the damaged part is copied before it is replaced.

use std::{
    fs,
    path::{Path, PathBuf},
};

use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{BlockPos, ChunkPos, DimId, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_storage::{
    anvil::{RegionCompression, RegionFile, RegionPos},
    world_dir::WorldDir,
};

use super::tests::{D6TempDir, Harness};

const POS: ChunkPos = ChunkPos::new(0, 0);
const LAMP: BlockPos = BlockPos::new(5, -50, 5);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Damage {
    None,
    /// 主体的压缩流坏了。 / The blocks' compressed stream is broken.
    BlocksInflate,
    /// 主体解压得开，NBT 断了一半。 / The blocks inflate but their NBT is cut in half.
    BlocksNbt,
    EntitiesNbt,
    /// 两份都断了一半。 / Both are cut in half.
    Both,
}

fn cut_in_half(folder: &Path) {
    let path = folder.join(RegionPos::of(POS).file_name());
    let mut file = RegionFile::open(path, folder, RegionCompression::Zlib).unwrap();
    let bytes = file.read(POS, 1 << 24).unwrap().unwrap();
    file.write(POS, Some(&bytes[..bytes.len() / 2]), 1).unwrap();
}

fn copies(folder: &Path) -> Vec<PathBuf> {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.to_string_lossy().contains("_corrupted_"))
        .collect()
}

fn survives(open: impl Fn(&Path) -> Harness) {
    for damage in [
        Damage::None,
        Damage::BlocksInflate,
        Damage::BlocksNbt,
        Damage::EntitiesNbt,
        Damage::Both,
    ] {
        let tmp = D6TempDir::new("damaged-chunk");
        let dir = WorldDir::new(&tmp.0);
        let region = dir.region_dir(DimId::Overworld);
        let entities = dir.entities_dir(DimId::Overworld);
        let mut server = open(&tmp.0);
        server.ensure_loaded(&[POS]);
        server.set_block(LAMP, blocks::GLOWSTONE);
        server.world.islands.region.touch(LAMP);
        let cow = server.spawn_entity(Entity::cow(Vec3::new(4.5, -60.0, 4.5)));
        let home = &server.world.islands.region;
        let cow = home.entities.public_at(cow).unwrap().uuid;
        server.shut_down();
        drop(server);

        match damage {
            Damage::None => {}
            Damage::BlocksInflate => {
                let path = region.join(RegionPos::of(POS).file_name());
                let mut bytes = fs::read(&path).unwrap();
                let sector = u32::from_be_bytes(bytes[..4].try_into().unwrap()) >> 8;
                bytes[sector as usize * 4096 + 4] = 9;
                fs::write(&path, bytes).unwrap();
            }
            Damage::BlocksNbt => cut_in_half(&region),
            Damage::EntitiesNbt => cut_in_half(&entities),
            Damage::Both => {
                cut_in_half(&region);
                cut_in_half(&entities);
            }
        }
        let blocks_fine = matches!(damage, Damage::None | Damage::EntitiesNbt);
        let entities_fine = !matches!(damage, Damage::EntitiesNbt | Damage::Both);
        // 第二次开的是存过盘的：找回来的实体也要写得回去。
        // The second start reads what the first one saved: recovered entities are written back.
        for start in 0..2 {
            let mut server = open(&tmp.0);
            server.ensure_loaded(&[POS]);
            let home = &server.world.islands.region;
            let case = format!("{damage:?}, start {start}");
            assert_eq!(
                home.chunks.block(LAMP) == Some(blocks::GLOWSTONE),
                blocks_fine,
                "{case}"
            );
            assert_eq!(
                home.entities.uid_by_uuid(&cow).is_some(),
                entities_fine,
                "{case}"
            );
            let mark = LAMP.above();
            server.set_block(mark, blocks::STONE);
            server.world.islands.region.touch(mark);
            server.shut_down();
        }
        assert_eq!(
            copies(&region).len(),
            usize::from(!blocks_fine),
            "{damage:?}"
        );
        assert_eq!(
            copies(&entities).len(),
            usize::from(!entities_fine),
            "{damage:?}"
        );
    }
}

#[test]
fn intact_parts_of_a_damaged_chunk_survive_in_lockstep() {
    survives(|root| {
        Harness::new_loaded_with_save_threads_and_drive(
            2,
            root,
            0,
            crate::island::IslandDrive::Lockstep,
        )
    });
}

#[test]
fn intact_parts_of_a_damaged_chunk_survive_with_a_compute_pool() {
    survives(|root| Harness::new_loaded_with_save_and_threads(2, root, 2));
}
