use std::{path::PathBuf, time::Instant};

use mc_bamboo_core::{BlockPos, DimId};
use mc_bamboo_data::dimension::DimensionFacts;
use mc_bamboo_nbt::read_named;
use mc_bamboo_world::{LevelHeight, chunk::Chunk, column::ChunkColumn, store::ChunkStore};

use super::*;
use crate::{
    anvil::{RegionPos, RegionReader},
    chunk_nbt::{ChunkEncodeExtra, decode_bytes_in, encode_bytes},
};

const POS: ChunkPos = ChunkPos::new(-3, 7);

fn saved(column: &ChunkColumn, status: ChunkStatus) -> Vec<u8> {
    let extra = ChunkEncodeExtra {
        chunk_pos: POS,
        status: Some(status),
        ..Default::default()
    };
    encode_bytes(column, &extra).unwrap()
}

/// 照 `mc-bamboo-game` 的 `map.rs` 一格一格地看，慢但一眼看得出对不对。
/// Block by block like `map.rs` in `mc-bamboo-game`: slow, but plainly right.
fn plain(chunk: &Chunk, min_y: i32) -> Surface {
    let mut surface = Surface {
        color: [0; COLUMNS],
        height: [0; COLUMNS],
        depth: [0; COLUMNS],
    };
    for (x, z) in (0..16).flat_map(|z| (0..16).map(move |x| (x, z))) {
        let mut y = chunk.surface_y(x, z);
        let (mut state, mut depth) = (blocks::BEDROCK, 0);
        if y > min_y {
            loop {
                y -= 1;
                state = chunk.block(x, y, z);
                if state_map_color(state) != 0 || y <= min_y {
                    break;
                }
            }
            if y > min_y && state_fluid(state).fluid != 0 {
                let mut below = y - 1;
                loop {
                    let next = chunk.block(x, below, z);
                    below -= 1;
                    depth += 1;
                    if below <= min_y || state_fluid(next).fluid == 0 {
                        break;
                    }
                }
                if state_facts(state) & (1 << (facts::STURDY_FULL + 1)) == 0 {
                    state = state_fluid(state).legacy_block;
                }
            }
        }
        surface.put(z * 16 + x, (state_map_color(state), y, depth));
    }
    surface
}

/// 固定种子的随机数。 / Random numbers from a fixed seed.
fn random(mut seed: u64) -> impl FnMut(u64) -> i32 {
    move |below| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % below) as i32
    }
}

fn state(name: &str) -> u32 {
    mc_bamboo_data::block_by_name(name).unwrap().default_state
}

/// 高高低低的石头，上面有水、玻璃、含水的方块、树叶和空柱子。
/// Stone at all heights, with water, glass, waterlogged blocks, leaves and empty columns.
fn rough(facts: &DimensionFacts, seed: u64) -> Box<ChunkColumn> {
    let height = LevelHeight::of(facts);
    let mut store = ChunkStore::new_in(Chunk::empty_in(height, 0), facts.has_skylight);
    let mut next = random(seed);
    let tops = [
        blocks::WATER,
        state("minecraft:glass"),
        state("minecraft:seagrass"),
        state("minecraft:oak_leaves"),
        state("minecraft:sea_pickle"),
        state("minecraft:lava"),
        state("minecraft:poppy"),
        blocks::BEDROCK,
    ];
    for (x, z) in (0..16).flat_map(|z| (0..16).map(move |x| (x, z))) {
        let mut set = |y, state| {
            store.set_block(BlockPos::new(x, y, z), state);
        };
        let floor = facts.min_y + next(5) * next(40);
        for y in facts.min_y..floor {
            set(y, blocks::STONE);
        }
        for step in 0..next(4) * next(20) {
            set(floor + step, tops[next(8) as usize]);
        }
        if next(6) == 0 {
            let y = facts.min_y + next(facts.height as u64);
            set(y, tops[next(8) as usize]);
        }
    }
    store.finish_light_updates();
    store.take_column(ChunkPos::new(0, 0)).unwrap()
}

#[test]
fn matches_a_full_decode_column_by_column() {
    let mut reader = SurfaceReader::default();
    for dim in DimId::iter() {
        let facts = DimensionFacts::of(dim);
        for seed in 1..5 {
            let column = rough(facts, seed * 7919);
            let bytes = saved(&column, ChunkStatus::Full);
            let height = LevelHeight::of(facts);
            let decoded = decode_bytes_in(&bytes, height, facts.has_skylight).unwrap();
            let surface = reader.read(&bytes, POS, Roof::None).unwrap().unwrap();
            assert!(surface == plain(decoded.column.chunk(), facts.min_y));
        }
    }
}

#[test]
fn unfinished_chunks_and_other_chunks_are_not_shown() {
    let mut reader = SurfaceReader::default();
    let column = rough(DimensionFacts::of(DimId::Overworld), 5);
    let bytes = saved(&column, ChunkStatus::Features);
    assert_eq!(reader.read(&bytes, POS, Roof::None), Ok(None));
    let bytes = saved(&column, ChunkStatus::Full);
    let elsewhere = ChunkPos::new(POS.x + 32, POS.z);
    assert!(reader.read(&bytes, elsewhere, Roof::None).is_err());
}

/// 下界：顶上实心的一层下面是洞，洞底是岩浆或者石头；一路实心的看见基岩下面那一格。
/// The Nether: caves under a solid lid with lava or rock at the bottom; where it is solid all the
/// way, the block under the bedrock shows.
#[test]
fn the_ground_is_found_under_a_roof() {
    let facts = DimensionFacts::of(DimId::Nether);
    let height = LevelHeight::of(facts);
    let rack = state("minecraft:netherrack");
    let mut store = ChunkStore::new_in(Chunk::empty_in(height, 0), facts.has_skylight);
    for (x, z) in (0..16).flat_map(|z| (0..16).map(move |x| (x, z))) {
        for y in 0..128 {
            let state = match (x, y) {
                (_, 0 | 127) => blocks::BEDROCK,
                (0..8, 32..100) => blocks::AIR,
                (0..4, 20..32) => blocks::LAVA,
                _ => rack,
            };
            store.set_block(BlockPos::new(x, y, z), state);
        }
    }
    store.finish_light_updates();
    let column = store.take_column(ChunkPos::new(0, 0)).unwrap();
    let bytes = saved(&column, ChunkStatus::Full);
    let mut reader = SurfaceReader::default();
    let lava = state_map_color(blocks::LAVA);
    let rack = state_map_color(rack);
    for roof in [Roof::Below(127), Roof::Guess] {
        let surface = reader.read(&bytes, POS, roof).unwrap().unwrap();
        let at = |x: usize| (surface.color[x], surface.height[x], surface.depth[x]);
        assert_eq!(at(0), (lava, 31, 12));
        assert_eq!(at(5), (rack, 31, 0));
        assert_eq!(at(12), (rack, 126, 0));
    }
    let above = reader.read(&bytes, POS, Roof::None).unwrap().unwrap();
    assert_eq!(above.height, [127; COLUMNS]);
}

/// 截断的、改坏的字节只会报错，不会崩，也不会占掉大块内存。
/// Truncated or altered bytes fail cleanly.
#[test]
fn damaged_bytes_never_panic() {
    let bytes = saved(
        &rough(DimensionFacts::of(DimId::Overworld), 3),
        ChunkStatus::Full,
    );
    let mut reader = SurfaceReader::default();
    for end in (0..bytes.len()).step_by(997) {
        assert!(reader.read(&bytes[..end], POS, Roof::None).is_err());
    }
    let mut next = random(99);
    for _ in 0..400 {
        let mut bytes = bytes.clone();
        for _ in 0..=next(4) {
            let at = next(bytes.len() as u64) as usize;
            bytes[at] = next(256) as u8;
        }
        let _ = reader.read(&bytes, POS, Roof::Guess);
    }
}

/// 拿真的存档对拍，顺便计时：`BAMBOO_REGIONS` 是一个主世界的 `region` 目录。
///
/// Compare on a real save and time it; `BAMBOO_REGIONS` is the `region` folder of an overworld.
///
/// ```text
/// BAMBOO_REGIONS=... cargo test --release -p mc-bamboo-storage surface -- --ignored --nocapture
/// ```
#[test]
#[ignore = "要给一个真的存档"]
fn matches_a_full_decode_of_a_real_save() {
    let folder = PathBuf::from(std::env::var_os("BAMBOO_REGIONS").expect("BAMBOO_REGIONS"));
    let mut reader = SurfaceReader::default();
    let (mut chunks, mut fast, mut full, mut unpack) = (0u32, 0.0, 0.0, 0.0);
    for entry in std::fs::read_dir(&folder).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        let Some(at) = RegionPos::from_file_name(&name) else {
            continue;
        };
        let mut region = RegionReader::open(&folder, at).unwrap();
        // 每个文件抽十几块，跟整份比起来快得多。 / A sample of every file is enough.
        for pos in region.chunks_in_file_order(at).into_iter().step_by(61) {
            let start = Instant::now();
            let bytes = region.read(pos, 1 << 24).unwrap().unwrap();
            unpack += start.elapsed().as_secs_f64();
            let start = Instant::now();
            let surface = reader.read(&bytes, pos, Roof::None).unwrap();
            fast += start.elapsed().as_secs_f64();
            let start = Instant::now();
            assert!(read_named(&bytes, Accounter::uncompressed_quota()).is_ok());
            let decoded = decode_bytes_in(&bytes, LevelHeight::OVERWORLD, true).unwrap();
            full += start.elapsed().as_secs_f64();
            if let Some(surface) = surface {
                assert!(surface == plain(decoded.column.chunk(), -64), "{pos:?}");
                chunks += 1;
            }
        }
    }
    let each = |total: f64| total / f64::from(chunks) * 1e6;
    println!(
        "{chunks} chunks: read and inflate {:.0} us, surface {:.0} us, full decode {:.0} us",
        each(unpack),
        each(fast),
        each(full)
    );
}
