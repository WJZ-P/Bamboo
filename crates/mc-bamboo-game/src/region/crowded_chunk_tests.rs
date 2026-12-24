//! 一个区块里方块实体很多时，存盘、读盘和插件读区块要多久。
//!
//! `cargo test -p mc-bamboo-game --release --lib crowded_chunk -- --ignored --nocapture --test-threads 1`
//!
//! 每行末尾是写出的字节的散列，换一版代码再跑，一样就说明写出的东西没变。
//!
//! What saving, loading and a plugin's read of a chunk cost when it holds many block entities.
//! Each row ends with a hash of the bytes written, so running two versions of the code shows
//! whether the output changed.

use std::hash::{DefaultHasher, Hash, Hasher};

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::blocks;
use mc_bamboo_nbt::Tag;

use super::{
    Region,
    chunk_content::{decode, encode},
    column::RegionColumn,
};
use crate::{
    chunk_codec::{ChunkCodec, InlineCodec, PackedChunk},
    plugin::chunks::{Copied, Packed},
    world::entity_phase_bench::process_counters,
};

const CHUNK: ChunkPos = ChunkPos::new(-3, 5);
const FLOOR: i32 = -60;

/// 第几个方块实体在哪一格（区块内坐标）。 / The cell of the n-th block entity, chunk-local.
fn cell(index: usize) -> (usize, i32, usize) {
    (index % 16, FLOOR + (index / 256) as i32, index / 16 % 16)
}

/// 一柱 `states` 轮着放、共 `count` 个方块实体，像从盘上读来的，条目按 `edit` 改过。
/// A column of `count` block entities cycling through `states`, as if read from disk after `edit`
/// changed its entries.
fn crowded(count: usize, states: &[u32], edit: impl FnOnce(&mut Vec<Tag>)) -> Tag {
    let mut column = RegionColumn::from_template();
    let chunk = column.column_mut().chunk_mut();
    for index in 0..count {
        let (x, y, z) = cell(index);
        chunk.set_block(x, y, z, states[index % states.len()]);
    }
    let mut tag = encode(&column, CHUNK).unwrap().chunk;
    let Tag::Compound(root) = &mut tag else {
        unreachable!()
    };
    let (_, entries) = root
        .iter_mut()
        .find(|(key, _)| key == "block_entities")
        .unwrap();
    let Tag::List(entries) = entries else {
        unreachable!()
    };
    assert_eq!(entries.len(), count);
    edit(entries);
    tag
}

fn put(tag: &mut Tag, key: &str, value: Tag) {
    let Tag::Compound(fields) = tag else {
        unreachable!()
    };
    fields.retain(|(existing, _)| existing != key);
    fields.push((key.to_owned(), value));
}

fn item(slot: usize, id: &str, count: i32) -> Tag {
    Tag::Compound(vec![
        ("Slot".into(), Tag::Byte(slot as i8)),
        ("id".into(), Tag::String(id.into())),
        ("count".into(), Tag::Int(count)),
    ])
}

fn hash_of(packed: &PackedChunk) -> u64 {
    let mut hasher = DefaultHasher::new();
    packed.chunk.hash(&mut hasher);
    packed.entities.hash(&mut hasher);
    packed.poi.hash(&mut hasher);
    hasher.finish()
}

/// 没动过的读档区块。 / A freshly read column.
fn read(tag: &Tag) -> Box<RegionColumn> {
    decode(CHUNK, tag, None).unwrap().column
}

fn loaded(tag: &Tag) -> Region {
    let mut region = Region::new(2, 20, false);
    drop(region.take_columns(&[CHUNK].into_iter().collect()));
    region
        .insert_column(CHUNK, read(tag))
        .map_err(|_| "放不进去")
        .unwrap();
    region
}

/// 跑几遍，取最少的指令数和时间。 / The fewest instructions and least time of several runs.
fn cost<T>(mut work: impl FnMut() -> T) -> (f64, f64, T) {
    let (mut least, mut quickest, mut last) = (u64::MAX, f64::MAX, None);
    for _ in 0..5 {
        drop(last.take());
        let before = process_counters();
        let began = std::time::Instant::now();
        last = Some(work());
        quickest = quickest.min(began.elapsed().as_secs_f64() * 1e3);
        if let (Some(before), Some(after)) = (before, process_counters()) {
            least = least.min(after.0 - before.0);
        }
    }
    (least as f64 / 1e6, quickest, last.unwrap())
}

#[test]
#[ignore = "量耗时 / measures cost"]
fn costs() {
    let scenes: [(&str, &[u32]); 5] = [
        ("chest", &[blocks::CHEST]),
        ("hopper", &[blocks::HOPPER]),
        ("comparator", &[blocks::COMPARATOR]),
        ("crafter", &[blocks::CRAFTER]),
        (
            "mixed",
            &[
                blocks::CHEST,
                blocks::HOPPER,
                blocks::FURNACE,
                blocks::COMPARATOR,
                blocks::OAK_SIGN,
                blocks::BARREL,
            ],
        ),
    ];
    for (name, states) in scenes {
        for count in [0, 100, 1000, 3000] {
            let tag = crowded(count, states, |entries| {
                for (index, entry) in entries.iter_mut().enumerate() {
                    match states[index % states.len()] {
                        blocks::CHEST | blocks::BARREL => {
                            let items = (0..9).map(|slot| item(slot * 3, "minecraft:stone", 64));
                            put(entry, "Items", Tag::List(items.collect()));
                        }
                        blocks::HOPPER => {
                            let items = vec![item(0, "minecraft:coal", 1 + (index % 60) as i32)];
                            put(entry, "Items", Tag::List(items));
                        }
                        blocks::COMPARATOR => {
                            put(entry, "OutputSignal", Tag::Int((index % 16) as i32));
                        }
                        _ => {}
                    }
                }
            });
            let column = read(&tag);
            let region = loaded(&tag);
            let (load, load_ms, _) = cost(|| read(&tag));
            let (unload, unload_ms, saved) = cost(|| InlineCodec.encode(CHUNK, &column).unwrap());
            let (live, live_ms, snapshot) =
                cost(|| region.encode_loaded_column(CHUNK).unwrap().unwrap());
            let (copy, copy_ms, _) = cost(|| Copied::from_region(&region, CHUNK).unwrap());
            let (pack, pack_ms, _) = cost(|| Packed::of_column(&column, CHUNK));
            let (cells, cells_ms, _) = cost(|| {
                (0..count)
                    .map(|index| {
                        let (x, y, z) = cell(index);
                        let at = BlockPos::new(CHUNK.x * 16 + x as i32, y, CHUNK.z * 16 + z as i32);
                        super::block_entity_cell::read(&region, at).unwrap()
                    })
                    .collect::<Vec<_>>()
            });
            println!(
                "CROWD {name} n={count} decode={load:.2}M/{load_ms:.2}ms \
                 unload={unload:.2}M/{unload_ms:.2}ms snapshot={live:.2}M/{live_ms:.2}ms \
                 copy={copy:.2}M/{copy_ms:.2}ms pack={pack:.2}M/{pack_ms:.2}ms \
                 cells={cells:.2}M/{cells_ms:.2}ms hash={:016x}/{:016x}",
                hash_of(&saved),
                hash_of(&snapshot),
            );
        }
    }
}

struct Dice(u64);

impl Dice {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }
}

const KINDS: &[(u32, &str)] = &[
    (blocks::CHEST, "minecraft:chest"),
    (blocks::BARREL, "minecraft:barrel"),
    (blocks::HOPPER, "minecraft:hopper"),
    (blocks::FURNACE, "minecraft:furnace"),
    (blocks::COMPARATOR, "minecraft:comparator"),
    (blocks::CRAFTER, "minecraft:crafter"),
    (blocks::CHISELED_BOOKSHELF, "minecraft:chiseled_bookshelf"),
    (blocks::JUKEBOX, "minecraft:jukebox"),
    (blocks::OAK_SIGN, "minecraft:sign"),
    (blocks::LECTERN, "minecraft:lectern"),
    (blocks::COMMAND_BLOCK, "minecraft:command_block"),
    (blocks::DECORATED_POT, "minecraft:decorated_pot"),
    (blocks::TEST_BLOCK, "minecraft:test_block"),
    (blocks::BEEHIVE, "minecraft:beehive"),
];

/// 乱改条目：不认识的键、打乱顺序；`damaged` 时还有换了类型、坐标不对或者没有、同一格两条。
/// Mangle entries: unknown keys and a shuffled order, and when `damaged` also other types, wrong or
/// missing positions and two for one cell.
fn mangle(dice: &mut Dice, damaged: bool, entries: &mut Vec<Tag>) {
    for entry in entries.iter_mut() {
        if dice.below(3) == 0 {
            put(entry, "plugin:mark", Tag::Int(dice.below(1000) as i32));
        }
        if dice.below(4) == 0 {
            let items = vec![item(
                dice.below(5),
                "minecraft:coal",
                1 + dice.below(64) as i32,
            )];
            put(entry, "Items", Tag::List(items));
        }
        match dice.below(24) + if damaged { 0 } else { 4 } {
            0 => put(
                entry,
                "id",
                Tag::String(KINDS[dice.below(KINDS.len())].1.into()),
            ),
            1 => put(entry, "id", Tag::String("other:machine".into())),
            2 => put(entry, "x", Tag::Int(dice.below(64) as i32 - 60)),
            3 => put(entry, "y", Tag::String("high".into())),
            8 => put(entry, "RecordItem", {
                Tag::Compound(vec![
                    ("id".into(), Tag::String("minecraft:music_disc_cat".into())),
                    ("count".into(), Tag::Int(1)),
                ])
            }),
            5 => put(entry, "ticks_since_song_started", Tag::Long(40)),
            6 => put(entry, "OutputSignal", Tag::Int(dice.below(16) as i32)),
            7 => put(
                entry,
                "last_interacted_slot",
                Tag::Int(dice.below(6) as i32),
            ),
            4 => put(entry, "disabled_slots", Tag::IntArray(vec![1, 4])),
            _ => {}
        }
    }
    for _ in 0..if damaged { entries.len() / 10 } else { 0 } {
        let mut again = entries[dice.below(entries.len())].clone();
        put(&mut again, "OutputSignal", Tag::Int(dice.below(16) as i32));
        entries.push(again);
    }
    for index in (1..entries.len()).rev() {
        entries.swap(index, dice.below(index + 1));
    }
}

/// 卸载时存的和还加载着时存的一样，存过一遍再读再存也不变；`print` 时报出散列。
/// Unloading writes what a snapshot of the loaded chunk writes, and reading that back and saving
/// again changes nothing. Prints the hashes when asked.
fn compare(seeds: u64, print: bool) {
    let mut all = DefaultHasher::new();
    for seed in 1..=seeds {
        let mut dice = Dice(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15));
        let damaged = seed % 2 == 0;
        let states: Vec<u32> = (0..1 + dice.below(300))
            .map(|_| KINDS[dice.below(KINDS.len())].0)
            .collect();
        let tag = crowded(states.len(), &states, |entries| {
            mangle(&mut dice, damaged, entries)
        });
        let unloaded = InlineCodec.encode(CHUNK, &read(&tag)).unwrap();
        hash_of(&unloaded).hash(&mut all);
        let mut region = loaded(&tag);
        let snapshot = region.encode_loaded_column(CHUNK).unwrap().unwrap();
        hash_of(&snapshot).hash(&mut all);
        if !damaged && !print {
            assert!(snapshot == unloaded, "{seed}");
            let again = InlineCodec.decode(CHUNK, &unloaded).unwrap().column;
            assert!(
                InlineCodec.encode(CHUNK, &again).unwrap() == unloaded,
                "{seed}"
            );
        }
        // 换掉几格方块，再塞几条没有坐标的条目。
        // Replace a few blocks and leave a few entries without a position.
        for _ in 0..states.len() / 4 {
            let (x, y, z) = cell(dice.below(states.len()));
            let at = BlockPos::new(CHUNK.x * 16 + x as i32, y, CHUNK.z * 16 + z as i32);
            let (state, id) = KINDS[dice.below(KINDS.len())];
            match dice.below(3) {
                0 => drop(region.chunks.set_block(at, blocks::STONE)),
                1 => drop(region.chunks.set_block(at, state)),
                _ => {
                    let lost = vec![("id".to_owned(), Tag::String(id.into()))];
                    region
                        .chunks
                        .set_preserved_block_entity(at, Tag::Compound(lost));
                }
            }
        }
        let changed = region.encode_loaded_column(CHUNK).unwrap().unwrap();
        hash_of(&changed).hash(&mut all);
        for index in 0..states.len() {
            let (x, y, z) = cell(index);
            let at = BlockPos::new(CHUNK.x * 16 + x as i32, y, CHUNK.z * 16 + z as i32);
            format!("{:?}", super::block_entity_cell::read(&region, at)).hash(&mut all);
        }
    }
    if print {
        println!("CROWD random seeds={seeds} hash={:016x}", all.finish());
    }
}

#[test]
fn a_crowded_chunk_saves_the_same_loaded_and_unloaded() {
    compare(8, false);
}

#[test]
#[ignore = "给两版代码对照 / compares two versions of the code"]
fn random_hashes() {
    compare(400, true);
}
