//! 已有存档的区块读写耗时：拿一个真实世界目录里的全部区块，分段量解压、NBT 建树、
//! 整柱解码（方块、光照、方块实体、实体、POI，和读盘交付走同一个 `ChunkCodec`）、
//! 整柱编码和压缩，并核对「读进来再写出去」逐字节不变。
//!
//! ```text
//! cargo run --release -p mc-bamboo-game --example save_codec_bench -- \
//!     --world <世界目录> [--rounds 3] [--limit 0]
//!     [--only decode|encode|names|sync|light]
//! ```
//!
//! 每一段对全部区块各跑 `--rounds` 轮，报告每柱的均值和中位数（取各轮中位数里最小的
//! 一轮）。只读世界目录，不写任何东西。
//!
//! Chunk read/write cost on an existing save: every chunk of a real world
//! directory, timed per stage (inflate, NBT tree, whole-column decode through the
//! same `ChunkCodec` disk loads use, whole-column encode, compression), plus a
//! check that a decode followed by an encode gives back the same bytes. Read-only.

use std::{
    hint::black_box,
    path::{Path, PathBuf},
    time::Instant,
};

use mc_bamboo_core::ChunkPos;
use mc_bamboo_game::chunk_codec::{ChunkCodec, InlineCodec, PackedChunk};
use mc_bamboo_nbt::{Accounter, read_named};
use mc_bamboo_storage::anvil::{RegionCompression, RegionFile, RegionPos, sync_batch};

/// 解压上限，和 IO 线程一致。
const READ_LIMIT: usize = 1 << 24;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let option = |name: &str| {
        args.iter()
            .position(|arg| arg == name)
            .and_then(|index| args.get(index + 1))
            .cloned()
    };
    let world = PathBuf::from(option("--world").expect("--world <目录>"));
    let rounds: usize = option("--rounds").map_or(3, |value| value.parse().expect("--rounds"));
    let limit: usize = option("--limit").map_or(0, |value| value.parse().expect("--limit"));
    let base = world.join("dimensions/minecraft/overworld");

    // 1. 读出全部区块的压缩字节（顺便量读盘加解压）。
    let mut chunks = load_chunks(&base, limit);
    println!(
        "chunks {} (entities {}, poi {}), raw chunk NBT {:.1} MiB",
        chunks.len(),
        chunks
            .iter()
            .filter(|c| c.packed.entities.is_some())
            .count(),
        chunks.iter().filter(|c| c.packed.poi.is_some()).count(),
        chunks
            .iter()
            .map(|c| c.packed.chunk.as_ref().map_or(0, Vec::len))
            .sum::<usize>() as f64
            / 1048576.0
    );
    let codec = InlineCodec;
    // `--only decode|encode` 只反复跑这一段，给采样器用。
    // `--only decode|encode` repeats just that stage, for a sampling profiler.
    if option("--only").as_deref() == Some("sync") {
        sync_bench(
            &base,
            &PathBuf::from(option("--scratch").expect("--scratch <目录>")),
            rounds,
        );
        return;
    }
    if option("--only").as_deref() == Some("names") {
        // 只量按注册名找方块：取世界里全部调色板项的名字，逐个查。
        // Time block lookups by registry name over every palette entry in the world.
        let names = palette_names(&chunks);
        let lookups = stage_indexed(rounds, names.len(), |index| {
            black_box(mc_bamboo_data::block_by_name(black_box(&names[index])));
        });
        println!(
            "names {}: mean {:.1} ns/lookup, total {:.2} ms",
            names.len(),
            lookups.total * 1e6 / names.len().max(1) as f64,
            lookups.total
        );
        return;
    }
    if option("--only").as_deref() == Some("light") {
        // 天空光源表：整柱解码里的一步，单独量一遍（读盘组装每柱算一次）。
        // The sky-light source table, one step of a whole-column decode, timed on
        // its own (a disk assembly computes it once per column).
        let columns: Vec<_> = chunks
            .iter()
            .map(|chunk| codec.decode(chunk.pos, &chunk.packed).expect("解码").column)
            .collect();
        let light = stage_indexed(rounds, columns.len(), |index| {
            black_box(mc_bamboo_world::light::SkyLightSources::fill_from(
                columns[index].chunk_column().chunk(),
            ));
        });
        println!(
            "    light: mean {:.4} ms/col, median {:.4} ms/col, total {:.1} ms",
            light.mean, light.median, light.total
        );
        return;
    }
    if let Some(only) = option("--only") {
        let columns: Vec<_> = chunks
            .iter()
            .map(|chunk| codec.decode(chunk.pos, &chunk.packed).expect("解码").column)
            .collect();
        for _ in 0..rounds {
            for (chunk, column) in chunks.iter().zip(&columns) {
                match only.as_str() {
                    "decode" => drop(black_box(codec.decode(chunk.pos, &chunk.packed))),
                    "encode" => drop(black_box(codec.encode(chunk.pos, column))),
                    _ => panic!("--only decode|encode"),
                }
            }
        }
        return;
    }

    let inflate = stage(rounds, &chunks, |chunk| {
        if chunk.compressed.is_empty() {
            return;
        }
        black_box(
            RegionCompression::Zlib
                .decompress(&chunk.compressed, READ_LIMIT)
                .expect("解压"),
        );
    });
    let parse = stage(rounds, &chunks, |chunk| {
        let bytes = chunk.packed.chunk.as_deref().expect("区块");
        black_box(read_named(bytes, Accounter::uncompressed_quota()).expect("建树"));
    });
    let decode = stage(rounds, &chunks, |chunk| {
        black_box(codec.decode(chunk.pos, &chunk.packed).expect("解码"));
    });
    // 编码要现成的盒子：每柱解一次留着。
    let columns: Vec<_> = chunks
        .iter()
        .map(|chunk| codec.decode(chunk.pos, &chunk.packed).expect("解码").column)
        .collect();
    let encode = stage_indexed(rounds, chunks.len(), |index| {
        black_box(
            codec
                .encode(chunks[index].pos, &columns[index])
                .expect("编码"),
        );
    });
    let encoded: Vec<PackedChunk> = chunks
        .iter()
        .zip(&columns)
        .map(|(chunk, column)| codec.encode(chunk.pos, column).expect("编码"))
        .collect();
    let compress = stage_indexed(rounds, chunks.len(), |index| {
        black_box(
            RegionCompression::Zlib
                .compress(encoded[index].chunk.as_deref().expect("区块"))
                .expect("压缩"),
        );
    });

    // 区块那一份压缩后的总大小（换压缩实现时对照压缩率）。
    // Total compressed size of the chunk files (to compare compressors).
    let compressed: usize = encoded
        .iter()
        .map(|again| {
            RegionCompression::Zlib
                .compress(again.chunk.as_deref().expect("区块"))
                .expect("压缩")
                .len()
        })
        .sum();
    println!(
        "compressed chunk NBT {:.2} MiB (on disk {:.2} MiB)",
        compressed as f64 / 1048576.0,
        chunks.iter().map(|c| c.compressed.len()).sum::<usize>() as f64 / 1048576.0
    );
    // 往返：读进来再写出去，三份字节都不变。
    let mut changed = [0usize; 3];
    for (chunk, again) in chunks.iter_mut().zip(&encoded) {
        if chunk.packed.chunk != again.chunk {
            changed[0] += 1;
        }
        if chunk.packed.entities != again.entities {
            changed[1] += 1;
        }
        if chunk.packed.poi != again.poi {
            changed[2] += 1;
        }
    }
    println!(
        "round trip changed: chunk {} entities {} poi {}",
        changed[0], changed[1], changed[2]
    );
    // 全部编码结果的摘要：换实现前后对照编码字节是否完全一致。
    // Digest of every encoded byte, to compare encoders across builds.
    let mut digest = 0xcbf2_9ce4_8422_2325u64;
    for again in &encoded {
        for bytes in [&again.chunk, &again.entities, &again.poi] {
            for &byte in bytes.as_deref().unwrap_or_default() {
                digest = (digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
            digest = (digest ^ 0xff).wrapping_mul(0x0100_0000_01b3);
        }
    }
    println!("encoded digest {digest:016x}");
    // `--dump <目录>`：把第一处变化的两份写成 SNBT，供比对。
    if let Some(dir) = option("--dump") {
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("建目录");
        let snbt = |bytes: &[u8]| {
            let (_, entries) = read_named(bytes, Accounter::unlimited()).expect("建树");
            mc_bamboo_nbt::Tag::Compound(entries).to_snbt()
        };
        for (kind, pick) in [("chunk", 0usize), ("entities", 1)] {
            let get = |packed: &PackedChunk| match pick {
                0 => packed.chunk.clone(),
                _ => packed.entities.clone(),
            };
            if let Some((chunk, again)) = chunks
                .iter()
                .zip(&encoded)
                .find(|(chunk, again)| get(&chunk.packed) != get(again))
            {
                let before = get(&chunk.packed)
                    .map(|bytes| snbt(&bytes))
                    .unwrap_or_default();
                let after = get(again).map(|bytes| snbt(&bytes)).unwrap_or_default();
                std::fs::write(
                    dir.join(format!("{kind}-disk.nbt")),
                    get(&chunk.packed).unwrap_or_default(),
                )
                .expect("写");
                std::fs::write(
                    dir.join(format!("{kind}-again.nbt")),
                    get(again).unwrap_or_default(),
                )
                .expect("写");
                std::fs::write(dir.join(format!("{kind}-disk.snbt")), before).expect("写");
                std::fs::write(dir.join(format!("{kind}-again.snbt")), after).expect("写");
                println!("dumped {kind} {:?}", chunk.pos);
            }
        }
    }
    for (name, samples) in [
        ("inflate", inflate),
        ("nbt-tree", parse),
        ("decode", decode),
        ("encode", encode),
        ("compress", compress),
    ] {
        println!(
            "{name:>9}: mean {:.3} ms/col, median {:.3} ms/col, total {:.1} ms",
            samples.mean, samples.median, samples.total
        );
    }
}

/// 落盘对照：把世界的全部区域文件拷到 `scratch`，每轮每个文件改写 16 个区块，
/// 交替用「逐个 `sync`」和「`sync_batch` 一批」落盘，各记墙钟。
///
/// Sync comparison: copy every region file of the world into `scratch`; each
/// round rewrites 16 chunks per file and syncs them either one by one or as
/// one `sync_batch`, alternating, timing each.
fn sync_bench(base: &Path, scratch: &Path, rounds: usize) {
    let _ = std::fs::remove_dir_all(scratch);
    let mut files = Vec::new();
    for kind in ["region", "entities", "poi"] {
        let dir = scratch.join(kind);
        std::fs::create_dir_all(&dir).expect("建目录");
        let Ok(entries) = std::fs::read_dir(base.join(kind)) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let target = dir.join(entry.file_name());
            std::fs::copy(entry.path(), &target).expect("拷贝");
            files.push((target, dir.clone()));
        }
    }
    let mut regions: Vec<RegionFile> = files
        .iter()
        .map(|(path, dir)| RegionFile::open(path, dir, RegionCompression::Zlib).expect("打开"))
        .collect();
    let touch = |regions: &mut [RegionFile], round: usize| {
        for region in regions.iter_mut() {
            let name = region
                .path()
                .file_name()
                .expect("文件名")
                .to_string_lossy()
                .into_owned();
            let mut parts = name.trim_end_matches(".mca").split('.').skip(1);
            let rx: i32 = parts.next().expect("x").parse().expect("x");
            let rz: i32 = parts.next().expect("z").parse().expect("z");
            let mut written = 0;
            for index in 0..1024 {
                let pos = ChunkPos::new(rx * 32 + index % 32, rz * 32 + index / 32);
                if let Some(bytes) = region.read(pos, READ_LIMIT).expect("读") {
                    region.write(pos, Some(&bytes), round as i32).expect("写");
                    written += 1;
                    if written == 16 {
                        break;
                    }
                }
            }
        }
    };
    for (mode, sync) in [("warmup", false), ("warmup", true)] {
        touch(&mut regions, 0);
        run_sync(&mut regions, sync);
        let _ = mode;
    }
    for round in 0..rounds.max(1) {
        for batch in [false, true] {
            touch(&mut regions, round + 1);
            let dirty = regions.iter().filter(|region| region.is_dirty()).count();
            let start = Instant::now();
            run_sync(&mut regions, batch);
            println!(
                "sync {} files {dirty}: {:.2} ms",
                if batch { "batch" } else { "each " },
                start.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
    drop(regions);
    let _ = std::fs::remove_dir_all(scratch);
}

fn run_sync(regions: &mut [RegionFile], batch: bool) {
    if batch {
        let mut all: Vec<&mut RegionFile> = regions.iter_mut().collect();
        assert!(sync_batch(&mut all).is_empty(), "落盘失败");
    } else {
        for region in regions.iter_mut() {
            region.sync().expect("落盘");
        }
    }
}

/// 全部区块的方块调色板项的注册名（含重复），按读盘顺序。
/// Registry names of every block palette entry, duplicates included, in load order.
fn palette_names(chunks: &[Chunk]) -> Vec<String> {
    use mc_bamboo_nbt::Tag;
    let field = |tag: &Tag, key: &str| match tag {
        Tag::Compound(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone()),
        _ => None,
    };
    let mut names = Vec::new();
    for chunk in chunks {
        let bytes = chunk.packed.chunk.as_deref().expect("区块");
        let (_, root) = read_named(bytes, Accounter::unlimited()).expect("建树");
        let Some(Tag::List(sections)) = field(&Tag::Compound(root), "sections") else {
            continue;
        };
        for section in &sections {
            let Some(Tag::List(palette)) =
                field(section, "block_states").and_then(|states| field(&states, "palette"))
            else {
                continue;
            };
            for entry in &palette {
                match entry {
                    Tag::String(name) => names.push(name.clone()),
                    other => {
                        if let Some(Tag::String(name)) = field(other, "id") {
                            names.push(name);
                        }
                    }
                }
            }
        }
    }
    names
}

struct Chunk {
    pos: ChunkPos,
    compressed: Vec<u8>,
    packed: PackedChunk,
}

struct Samples {
    mean: f64,
    median: f64,
    total: f64,
}

/// 全部区块的三份字节。区块那一份另留一份压缩的，量解压用。
fn load_chunks(base: &Path, limit: usize) -> Vec<Chunk> {
    let mut out = Vec::new();
    let mut regions: Vec<PathBuf> = std::fs::read_dir(base.join("region"))
        .expect("region 目录")
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "mca"))
        .collect();
    regions.sort();
    for path in regions {
        let name = path
            .file_name()
            .expect("文件名")
            .to_string_lossy()
            .into_owned();
        let mut parts = name.trim_end_matches(".mca").split('.').skip(1);
        let rx: i32 = parts.next().expect("x").parse().expect("x");
        let rz: i32 = parts.next().expect("z").parse().expect("z");
        let open = |kind: &str| {
            let file = base.join(kind).join(&name);
            file.exists().then(|| {
                RegionFile::open(&file, base.join(kind), RegionCompression::Zlib)
                    .expect("打开区域文件")
            })
        };
        let mut region = open("region").expect("区域文件");
        let mut entities = open("entities");
        let mut poi = open("poi");
        let raw = std::fs::read(&path).expect("读区域文件");
        for index in 0..1024 {
            let pos = ChunkPos::new(rx * 32 + index % 32, rz * 32 + index / 32);
            debug_assert_eq!(RegionPos::of(pos).file_name(), name);
            let Some(chunk) = region.read(pos, READ_LIMIT).expect("读区块") else {
                continue;
            };
            // 区块头里的扇区位置，取出压缩的载荷（外置的 `.mcc` 不量解压）。
            let entry = u32::from_be_bytes(raw[index as usize * 4..][..4].try_into().expect("4"));
            let start = (entry >> 8) as usize * 4096;
            let length = u32::from_be_bytes(raw[start..][..4].try_into().expect("4")) as usize;
            let compressed = if raw[start + 4] & 0x80 == 0 {
                raw[start + 5..start + 4 + length].to_vec()
            } else {
                Vec::new()
            };
            let chunk = Some(chunk);
            let side = |file: &mut Option<RegionFile>| {
                file.as_mut()
                    .and_then(|file| file.read(pos, READ_LIMIT).expect("读旁边的文件"))
            };
            out.push(Chunk {
                pos,
                compressed,
                packed: PackedChunk {
                    chunk,
                    entities: side(&mut entities),
                    poi: side(&mut poi),
                },
            });
            if limit != 0 && out.len() >= limit {
                return out;
            }
        }
    }
    out
}

fn stage(rounds: usize, chunks: &[Chunk], mut work: impl FnMut(&Chunk)) -> Samples {
    stage_indexed(rounds, chunks.len(), |index| work(&chunks[index]))
}

/// 每轮把全部区块各跑一次，记每柱的毫秒数；取中位数最小的一轮。
fn stage_indexed(rounds: usize, count: usize, mut work: impl FnMut(usize)) -> Samples {
    let mut best: Option<Samples> = None;
    for _ in 0..rounds.max(1) {
        let mut times: Vec<f64> = (0..count)
            .map(|index| {
                let start = Instant::now();
                work(index);
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        let total: f64 = times.iter().sum();
        times.sort_by(f64::total_cmp);
        let samples = Samples {
            mean: total / count.max(1) as f64,
            median: times.get(count / 2).copied().unwrap_or(0.0),
            total,
        };
        if best
            .as_ref()
            .is_none_or(|best| samples.median < best.median)
        {
            best = Some(samples);
        }
    }
    best.expect("至少一轮")
}
