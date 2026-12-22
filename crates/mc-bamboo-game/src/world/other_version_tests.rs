//! 运行中碰到别的版本存的区块：三份数据哪一份不对都不改盘上一个字节，世界正常关服，下次开服
//! 直接拒绝并说清有几个。
//!
//! A chunk of another version met at run time: whichever of its three parts it is in, not a byte
//! on disk changes, the world shuts down normally, and the next start refuses and says how many.

use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

use mc_bamboo_core::{ChunkPos, DimId};
use mc_bamboo_data::version::DATA_VERSION;
use mc_bamboo_nbt::{Compression, Tag, decompress, write_named};
use mc_bamboo_storage::{
    anvil::{RegionCompression, RegionFile, RegionPos},
    world_dir::WorldDir,
};

use super::{
    WorldStop,
    tests::{D6TempDir, Harness},
};

const POS: ChunkPos = ChunkPos::new(32016, 32016);

/// 盘上的一份：好的、别的版本存的（`None` 是没写版本）、压缩流坏了的。
///
/// One part on disk: fine, from another version (`None` when it has no version), or damaged.
#[derive(Clone, Copy, Debug)]
enum Part {
    Missing,
    Current,
    Other(Option<i32>),
    Damaged,
}

fn put(folder: PathBuf, part: Part, region: bool) -> Option<PathBuf> {
    let mut bytes = Vec::new();
    match part {
        Part::Missing => return None,
        Part::Current if region => {
            bytes = decompress(
                include_bytes!("../../tests/fixtures/registry-palette.nbt.zlib"),
                Compression::Zlib,
            )
            .unwrap();
        }
        Part::Current | Part::Damaged => unreachable!("只有主体用得到"),
        Part::Other(version) => {
            let mut entries = vec![("Position".to_owned(), Tag::IntArray(vec![POS.x, POS.z]))];
            if let Some(version) = version {
                entries.push(("DataVersion".to_owned(), Tag::Int(version)));
            }
            write_named("", &Tag::Compound(entries), &mut bytes);
        }
    }
    let path = folder.join(RegionPos::of(POS).file_name());
    RegionFile::open(&path, &folder, RegionCompression::Zlib)
        .unwrap()
        .write(POS, Some(&bytes), 7)
        .unwrap();
    Some(path)
}

fn damaged(folder: PathBuf) -> PathBuf {
    let path = put(folder, Part::Other(None), true).unwrap();
    let mut bytes = fs::read(&path).unwrap();
    bytes[8192 + 5..8192 + 12].fill(0);
    fs::write(&path, bytes).unwrap();
    path
}

fn meet_other_versions(open: impl Fn(&std::path::Path) -> Harness) {
    let old = Part::Other(Some(3465));
    for [chunk, entities, poi] in [
        [old, Part::Missing, Part::Missing],
        [
            Part::Other(Some(DATA_VERSION + 1)),
            Part::Missing,
            Part::Missing,
        ],
        [Part::Other(None), Part::Missing, Part::Missing],
        [Part::Current, old, Part::Missing],
        [Part::Current, Part::Missing, old],
        [Part::Missing, old, Part::Missing],
        [Part::Damaged, Part::Missing, old],
    ] {
        let case = format!("{chunk:?} {entities:?} {poi:?}");
        let tmp = D6TempDir::new("other-version");
        let mut server = open(&tmp.0);
        assert!(server.world.master.startup_error.is_none(), "{case}");
        assert!(server.world.tick().is_continue());
        // 开服时查过了，之后才放进来。 / Put in after the start checked the save.
        let dir = WorldDir::new(&tmp.0);
        let home = DimId::Overworld;
        let files: Vec<_> = [
            match chunk {
                Part::Damaged => Some(damaged(dir.region_dir(home))),
                part => put(dir.region_dir(home), part, true),
            },
            put(dir.entities_dir(home), entities, false),
            put(dir.poi_dir(home), poi, false),
        ]
        .into_iter()
        .flatten()
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect();
        server.world.load_chunks_unpaced(&[POS], 33);
        let start = Instant::now();
        while server.world.tick().is_continue() {
            assert!(!server.world.is_chunk_loaded(POS), "{case}");
            assert!(start.elapsed() < Duration::from_secs(60), "{case}");
            std::thread::yield_now();
        }
        assert_eq!(server.world.master.stop, WorldStop::Unsaved, "{case}");
        drop(server);
        for (path, before) in files {
            assert!(fs::read(&path).unwrap() == before, "{case}: {path:?}");
        }
        let error = crate::save_session::check_world(&tmp.0)
            .unwrap_err()
            .to_string();
        assert!(error.contains(" 1 个区块（主世界 1 个"), "{case}: {error}");
    }
}

#[test]
fn chunks_of_another_version_are_never_overwritten_in_lockstep() {
    meet_other_versions(|root| {
        Harness::new_loaded_with_save_threads_and_drive(
            2,
            root,
            0,
            crate::island::IslandDrive::Lockstep,
        )
    });
}

#[test]
fn chunks_of_another_version_are_never_overwritten_on_parallel_islands() {
    meet_other_versions(|root| Harness::new_islands_hybrid_with_save(2, root, 2, 2, true));
}
