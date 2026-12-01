//! 以前 Bamboo 写的区块调色板用 `{ Name, Properties }`（和 DataVersion 5023 写在一起，
//! 官方 26.3 读不出来）。这样的区块读进来以后要标成待存，下一次存盘换成 26.3 的
//! `{ id, properties }`，跑过一次新版 Bamboo 的旧世界就能自愈。
//!
//! Older Bamboo saves wrote chunk palettes as `{ Name, Properties }` next to DataVersion
//! 5023, which vanilla 26.3 cannot read. Such a chunk is marked unsaved when it is read, so
//! the next save rewrites it as `{ id, properties }` and an old world heals itself.

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::{block_of_state, blocks};
use mc_bamboo_nbt::{Accounter, Tag, read_named, write_named};
use mc_bamboo_storage::{
    anvil::{RegionCompression, RegionFile},
    chunk_nbt,
    world_dir::WorldDir,
};

use crate::world::tests::{D6TempDir, Harness, written_chunks};

/// 调色板项改成旧键名的区块。
///
/// The chunk whose palette entries get the old keys.
const OLD: ChunkPos = ChunkPos::new(0, 0);
/// 同一个区域文件里照新写法存着、读进来不改的区块。
///
/// A chunk in the same region file saved with the new keys and left alone.
const NEW: ChunkPos = ChunkPos::new(1, 0);
const OLD_AT: BlockPos = BlockPos::new(3, -60, 3);
const NEW_AT: BlockPos = BlockPos::new(19, -60, 3);

fn region_file(dir: &WorldDir) -> RegionFile {
    RegionFile::open(
        dir.region_dir(mc_bamboo_core::DimId::Overworld)
            .join("r.0.0.mca"),
        dir.region_dir(mc_bamboo_core::DimId::Overworld),
        RegionCompression::Zlib,
    )
    .expect("区域文件能打开")
}

fn read_chunk(dir: &WorldDir, pos: ChunkPos) -> Tag {
    let bytes = region_file(dir)
        .read(pos, 32 << 20)
        .expect("读区块")
        .expect("区块在盘上");
    let (_, entries) = read_named(&bytes, Accounter::uncompressed_quota()).expect("区块 NBT");
    Tag::Compound(entries)
}

/// 每一段方块调色板里的复合项（非默认状态）。
///
/// The compound entries (non-default states) of every block palette.
fn palette_entries(chunk: &mut Tag) -> Vec<&mut Vec<(String, Tag)>> {
    let Tag::Compound(root) = chunk else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (key, value) in root {
        let (true, Tag::List(sections)) = (key == "sections", value) else {
            continue;
        };
        for section in sections {
            let Tag::Compound(section) = section else {
                continue;
            };
            for (key, value) in section {
                let (true, Tag::Compound(container)) = (key == "block_states", value) else {
                    continue;
                };
                for (key, value) in container {
                    let (true, Tag::List(palette)) = (key == "palette", value) else {
                        continue;
                    };
                    out.extend(palette.iter_mut().filter_map(|entry| match entry {
                        Tag::Compound(entry) => Some(entry),
                        _ => None,
                    }));
                }
            }
        }
    }
    out
}

/// 区块里调色板复合项用到的键名。
///
/// The keys used by the chunk's compound palette entries.
fn palette_keys(mut chunk: Tag) -> Vec<String> {
    let mut keys: Vec<String> = palette_entries(&mut chunk)
        .into_iter()
        .flat_map(|entry| entry.iter().map(|(key, _)| key.clone()))
        .collect();
    keys.sort();
    keys.dedup();
    keys
}

/// 读旧写法的区块：方块照样读对，下一次存盘只重写这一个，写出来是 26.3 的键名。
/// 同一个区域文件里照新写法存着、没改过的区块不会因此多存一次。
///
/// A chunk with old palette keys reads back the same blocks, and the next save rewrites
/// it (and only it) with the 26.3 keys; an untouched new-format chunk is not saved again.
#[test]
fn a_chunk_with_old_palette_keys_is_rewritten_by_the_next_save() {
    let tmp = D6TempDir::new("legacy-palette");
    let dir = WorldDir::new(&tmp.0);
    dir.create_layout().expect("world layout");
    // 楼梯的第一个状态：朝北、上半、直、含水；再往后一个是不含水，都不是默认状态。
    // The stairs' first state is north / top / straight / waterlogged; the next one is
    // the same without water. Neither is the default state.
    let stairs = block_of_state(blocks::OAK_STAIRS)
        .expect("oak stairs")
        .first_state
        + 1;
    assert_ne!(stairs, blocks::OAK_STAIRS);

    // 第一局：两个区块各放一个非默认状态，关服存盘。
    // First run: one non-default state in each chunk, saved on shutdown.
    {
        let mut server = Harness::new_loaded_with_save(2, &tmp.0);
        server.ensure_loaded(&[OLD, NEW]);
        for at in [OLD_AT, NEW_AT] {
            server.set_block(at, stairs);
            server.region().touch(at);
        }
        server.tick();
        server.shut_down();
    }

    // 把 `OLD` 的调色板改回以前 Bamboo 的 `{ Name, Properties }`。
    // Turn `OLD`'s palette back into the old Bamboo `{ Name, Properties }`.
    let mut old = read_chunk(&dir, OLD);
    let mut renamed = 0;
    for entry in palette_entries(&mut old) {
        for (key, _) in entry.iter_mut() {
            let legacy = match key.as_str() {
                "id" => "Name",
                "properties" => "Properties",
                _ => continue,
            };
            *key = legacy.to_owned();
            renamed += 1;
        }
    }
    assert_eq!(renamed, 2, "楼梯那一项改了 id 和 properties 两个键");
    let mut bytes = Vec::new();
    write_named("", &old, &mut bytes);
    region_file(&dir)
        .write(OLD, Some(&bytes), 0)
        .expect("写回旧写法");
    assert_eq!(palette_keys(read_chunk(&dir, OLD)), ["Name", "Properties"]);
    assert_eq!(palette_keys(read_chunk(&dir, NEW)), ["id", "properties"]);

    // 第二局：读进来不动，存一次盘。
    // Second run: load both, change nothing, save once.
    let mut server = Harness::new_loaded_with_save(2, &tmp.0);
    server.ensure_loaded(&[OLD, NEW]);
    server.tick();
    assert_eq!(server.region().chunks.block(OLD_AT), Some(stairs));
    assert_eq!(server.region().chunks.block(NEW_AT), Some(stairs));
    server.world.islands.region.chunks.finish_light_updates();
    let host = &mut server.world.master.host;
    host.snapshot_all_dirty(&mut server.world.islands.all_mut(), 1);
    host.flush_io();
    let written = written_chunks(host);
    assert!(
        written.contains(&OLD),
        "旧写法的区块要重写，写了 {written:?}"
    );
    assert!(
        !written.contains(&NEW),
        "新写法、没改过的区块不用重写，写了 {written:?}"
    );
    assert_eq!(palette_keys(read_chunk(&dir, OLD)), ["id", "properties"]);
    let decoded = chunk_nbt::decode(&read_chunk(&dir, OLD)).expect("重写的区块能读");
    assert_eq!(
        decoded
            .column
            .chunk()
            .block(OLD_AT.x as usize, OLD_AT.y, OLD_AT.z as usize),
        stairs
    );
    server.shut_down();
}
