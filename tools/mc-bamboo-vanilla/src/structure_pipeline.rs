//! `structure-pipeline`：官方 `createStructures` / `createReferences` 对游戏里同一条
//! `structure_starts` / `structure_references` 纯函数的端到端对拍。
//!
//! Rust 写 queries.txt（每行 `seed cx cz`），Java 侧 `StructurePipelineOracle` 在 JVM 里
//! 造 17×17 个 ProtoChunk，跑官方两阶段，dump 每个中心区块的起点 / 引用 / 结构件清单；
//! Rust 用 `mc_bamboo_game::worldgen_structures` 复算并逐项比。0 不一致才算过，
//! `--break-self-test` 故意改坏一个引用确认比较器真的会报错。
//!
//! End-to-end oracle: vanilla's `createStructures` / `createReferences` against the
//! game's own pure structure-stage functions. Rust writes queries.txt; Java builds a
//! 17x17 ProtoChunk grid, runs both official stages and dumps starts/references/pieces.

use std::{fs, path::Path, process::Command};

use mc_bamboo_data::version;
use mc_bamboo_game::world_options::{LevelType, WorldGenConfig};
use mc_bamboo_worldgen::{
    beardifier::{Beardifier, Box3, TerrainAdjustment},
    dimension::Dimension,
    structure::world::StructureWorld,
};
use serde_json::Value;

const USAGE: &str = "usage: structure-pipeline <java> [--seeds N] [--chunks N] [--show N] [--break-self-test] \
     [--dimension overworld|nether|end] [--only beardifier]";

/// 覆盖村庄 / 前哨 / 要塞 / 矿井 / 沉船 / 海底遗迹 / 试炼密室等结构的种子与区块。
/// 种子 42 的 -20..20 扫描已知有矿井 / 试炼密室 / 废弃传送门；其余种子覆盖更多结构。
const QUERIES: &[(i64, i32, i32)] = &[
    // 种子 42 的 -40..40 扫描里确认过的起点，覆盖矿井 / 试炼密室 / 废弃传送门 /
    // 埋藏的宝藏 / 女巫小屋 / 沉船 / 古迹废墟 / 废弃营地 / 村庄等结构集。
    (42, 4, 0),
    (42, -3, -17),
    (42, 0, -17),
    (42, 3, 17),
    (42, 17, 7),
    (42, 19, -15),
    (42, -19, 11),
    (42, -39, -14),
    (42, -32, -16),
    (42, -30, 6),
    (42, -19, -38),
    (42, -17, 22),
    (42, -14, 21),
    (42, -13, 40),
    (42, 2, -34),
    (42, 12, 28),
    (42, 15, 39),
    (42, 16, 22),
    (42, 19, -24),
    (42, 35, 38),
    (42, 38, -25),
    (42, -6380, -6052), // minecraft:mansion
    (42, -197, -175),   // minecraft:mineshaft_mesa
    (42, -383, -289),   // minecraft:village_plains
    (42, -384, -289),   // 跨区块引用 / Neighbor reference
    (0, 0, 0),
    (1, 0, 0),
    (1, 34, 34),
    (-1, 100, -100),
    (123456789, 12, -7),
    (123456789, -500, 300),
    (-98765432123, 7, -13),
];

// 五种村庄、跨区块引用、前哨、古城、试炼密室、古迹废墟、要塞和空对照。
// Five villages, adjacent references, an outpost, ancient city, trial chambers,
// trail ruins, stronghold and an empty control.
const BEARD_QUERIES: &[(i64, i32, i32)] = &[
    (42, -383, -289),
    (42, -382, -289),
    (42, -383, -290),
    (42, -366, -319),
    (42, -393, -227),
    (42, 364, -29),
    (42, -351, 378),
    (42, -379, -303),
    (42, -165, 80),
    (42, 17, 7),
    (42, -405, 273),
    (42, -121, 96),
    (42, -121, 97),
    (42, -375, -22),
    (42, -374, -22),
    (0, 0, 0),
];

#[derive(Debug, Default)]
struct Options {
    show: usize,
    beard_only: bool,
    /// 故意改坏一个引用，确认对拍会报不一致（自检）。
    break_self_test: bool,
    /// `--dimension nether|end`：Bamboo 侧走 `StructureWorld`，另比每个结构件的完整
    /// `createTag`；不跑地形比较。
    /// `--dimension nether|end`: Bamboo runs `StructureWorld` and also compares every
    /// piece's full `createTag`; no terrain pass.
    dimension: Option<Dimension>,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            show: 8,
            ..Self::default()
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--show" => options.show = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?,
                "--break-self-test" => options.break_self_test = true,
                "--only" if args.next() == Some(&"beardifier") => options.beard_only = true,
                "--dimension" => {
                    let value = args.next().ok_or(USAGE)?;
                    let dimension = Dimension::parse(value).ok_or(USAGE)?;
                    options.dimension = (dimension != Dimension::Overworld).then_some(dimension);
                }
                // --seeds / --chunks 只影响提示信息，查询集固定，方便逐类覆盖统计。
                "--seeds" | "--chunks" => {
                    let _ = args.next().ok_or(USAGE)?;
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        if options.beard_only && options.dimension.is_some() {
            return Err(USAGE.to_owned());
        }
        Ok(options)
    }
}

struct JavaRow {
    starts: Vec<(String, usize)>,
    references: Vec<(String, i64)>,
    pieces: Vec<(String, String, [i32; 6])>,
    /// `--dimension` 时每个结构件的 `createTag`（结构名、规范化后的 SNBT）。
    /// Each piece's `createTag` under `--dimension` (structure, canonical SNBT).
    tags: Vec<(String, String)>,
}

#[derive(Debug, Default)]
struct Stats {
    rows: usize,
    comparisons: usize,
    starts: usize,
    references: usize,
    pieces: usize,
    mismatches: Vec<String>,
    /// `--dimension` 时比过的结构件 `createTag` 条数。
    /// Piece `createTag`s compared under `--dimension`.
    piece_tags: usize,
    density_samples: usize,
    nonzero_samples: usize,
    /// 逐方块比过的 terrain 格数。
    terrain_blocks: u64,
    terrain_chunks: usize,
    rigids: usize,
    junctions: usize,
    empty_beards: usize,
}

pub fn run(mut command: Command, queries_path: &Path, options: &[&str]) -> Result<(), String> {
    let options = Options::parse(options)?;
    let queries = match options.dimension {
        Some(dimension) => dimension_queries(dimension)?,
        None if options.beard_only => BEARD_QUERIES.to_vec(),
        None => QUERIES.to_vec(),
    };
    let text = queries
        .iter()
        .map(|(seed, x, z)| format!("{seed} {x} {z}\n"))
        .collect::<String>();
    fs::write(queries_path, text).map_err(|e| format!("cannot write queries: {e}"))?;
    command.arg(queries_path);
    if options.beard_only {
        command.arg("--beard-only");
    }
    if let Some(dimension) = options.dimension {
        command.args(["--dimension", dimension.name()]);
    }
    let output = command
        .output()
        .map_err(|e| format!("cannot run StructurePipelineOracle: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "StructurePipelineOracle failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    compare(&String::from_utf8_lossy(&output.stdout), &options)
}

fn compare(stdout: &str, options: &Options) -> Result<(), String> {
    let mut stats = Stats::default();
    let mut header_ok = false;
    for line in stdout.lines() {
        let value: Value =
            serde_json::from_str(line).map_err(|e| format!("bad oracle line: {e}"))?;
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or("oracle line has no type")?;
        match kind {
            "header" => {
                let reported = value
                    .get("version")
                    .and_then(Value::as_str)
                    .ok_or("header missing version")?;
                let protocol = value
                    .get("protocol")
                    .and_then(Value::as_i64)
                    .ok_or("header missing protocol")?;
                if reported != version::GAME_VERSION
                    || protocol != i64::from(version::PROTOCOL_VERSION)
                {
                    return Err(format!("oracle is {reported}/{protocol}"));
                }
                header_ok = true;
            }
            "structures" => on_row(&value, options, &mut stats)?,
            "terrain" => on_terrain(&value, options, &mut stats)?,
            "end" => {}
            other => return Err(format!("unexpected oracle line {other}")),
        }
    }
    if !header_ok {
        return Err("oracle did not emit a header".to_owned());
    }
    let Stats {
        rows,
        comparisons,
        starts,
        references,
        pieces,
        density_samples,
        nonzero_samples,
        terrain_blocks,
        terrain_chunks,
        rigids,
        junctions,
        empty_beards,
        mismatches,
        piece_tags,
    } = stats;
    println!(
        "structure-pipeline: {rows} rows, {comparisons} comparisons, {starts} starts, \
         {references} references, {pieces} pieces, {piece_tags} piece tags, \
         {rigids} rigids, {junctions} junctions, {empty_beards} empty beardifiers, \
         {terrain_chunks} terrain chunks / \
         {terrain_blocks} blocks, {} mismatches",
        mismatches.len()
    );
    if options.beard_only {
        if rows != BEARD_QUERIES.len() || rigids == 0 || junctions == 0 || empty_beards == 0 {
            return Err("incomplete coverage of the Beardifier queries".to_owned());
        }
    } else if options.dimension.is_none() {
        println!(
            "structure-pipeline: {density_samples} density samples, {nonzero_samples} nonzero"
        );
        if nonzero_samples == 0 {
            return Err("structure terrain fixtures have no density contribution".to_owned());
        }
    }
    if options.break_self_test {
        if options.beard_only && (mismatches.len() != 1 || !mismatches[0].contains("beard.rigids"))
        {
            return Err("expected exactly one changed Beardifier rigid".to_owned());
        }
        if mismatches.is_empty() {
            return Err(
                "self-test changed the inputs but the oracle reported 0 mismatches".to_owned(),
            );
        }
        println!(
            "structure-pipeline self-test: detector works ({} mismatches)",
            mismatches.len()
        );
        return Ok(());
    }
    if rows == 0 {
        return Err("structure-pipeline compared no rows".to_owned());
    }
    if !mismatches.is_empty() {
        for message in mismatches.iter().take(options.show) {
            eprintln!("  MISMATCH {message}");
        }
        return Err(format!(
            "structure-pipeline found {} mismatches",
            mismatches.len()
        ));
    }
    println!("structure-pipeline: 0 mismatches");
    Ok(())
}

/// 下界 / 末地的查询：几个种子在原点附近扫出的每个起点区块（下界化石太密，只取一部分），
/// 再加起点包围盒里的一个区块，让引用也有非起点的情况。
///
/// Nether / end queries: every start chunk found around the origin for a few seeds
/// (only part of the dense nether fossils), plus one chunk inside each start's box so
/// references also cover non-start chunks.
fn dimension_queries(dimension: Dimension) -> Result<Vec<(i64, i32, i32)>, String> {
    let worldgen = mc_bamboo_worldgen::Worldgen::shared()?;
    let (seeds, radius): (&[i64], i32) = match dimension {
        Dimension::End => (&[0, 1, 2, 3], 80),
        _ => (&[0, 42, 7, 123], 20),
    };
    let mut queries = Vec::new();
    for &seed in seeds {
        let generator =
            mc_bamboo_worldgen::chunk::Generator::for_dimension(worldgen, dimension, seed)?;
        let world = StructureWorld::new(worldgen, &generator, dimension)?;
        let mut fossils = 0;
        for cx in -radius..=radius {
            for cz in -radius..=radius {
                let starts = world.starts(cx, cz)?;
                for (name, start) in &starts.by_structure {
                    if name == "minecraft:nether_fossil" {
                        fossils += 1;
                        if fossils % 8 != 0 {
                            continue;
                        }
                    }
                    queries.push((seed, cx, cz));
                    let bb = start.bounding_box();
                    let inside = (
                        ((bb.min_x + bb.max_x) / 2) >> 4,
                        ((bb.min_z + bb.max_z) / 2) >> 4,
                    );
                    if inside != (cx, cz) {
                        queries.push((seed, inside.0, inside.1));
                    }
                }
            }
        }
    }
    queries.sort_unstable();
    queries.dedup();
    Ok(queries)
}

/// 规范化的 SNBT：复合标签的键排序，递归。
/// Canonical SNBT: compound keys sorted, recursively.
fn canonical_tag(tag: &mc_bamboo_nbt::Tag) -> mc_bamboo_nbt::Tag {
    use mc_bamboo_nbt::Tag;
    match tag {
        Tag::Compound(entries) => {
            let mut entries: Vec<(String, Tag)> = entries
                .iter()
                .map(|(key, value)| (key.clone(), canonical_tag(value)))
                .collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Tag::Compound(entries)
        }
        Tag::List(items) => Tag::List(items.iter().map(canonical_tag).collect()),
        other => other.clone(),
    }
}

fn on_row(value: &Value, options: &Options, stats: &mut Stats) -> Result<(), String> {
    let seed = value
        .get("seed")
        .and_then(Value::as_i64)
        .ok_or("missing seed")?;
    let x = value.get("x").and_then(Value::as_i64).ok_or("missing x")? as i32;
    let z = value.get("z").and_then(Value::as_i64).ok_or("missing z")? as i32;
    let java = parse_row(value)?;
    if options.dimension.is_none() {
        let expected = match (seed, x, z) {
            (42, -6380, -6052) => Some("minecraft:mansion"),
            (42, -197, -175) => Some("minecraft:mineshaft_mesa"),
            _ => None,
        };
        if let Some(name) = expected
            && !java
                .starts
                .iter()
                .any(|(id, count)| id == name && *count > 0)
        {
            return Err(format!("missing {name} fixture at ({seed},{x},{z})"));
        }
    }
    let config = WorldGenConfig {
        seed,
        level_type: LevelType::Normal,
        ..WorldGenConfig::default()
    };
    let data = match options.dimension {
        Some(dimension) => {
            let worldgen = mc_bamboo_worldgen::Worldgen::shared()?;
            let generator =
                mc_bamboo_worldgen::chunk::Generator::for_dimension(worldgen, dimension, seed)?;
            let world = StructureWorld::new(worldgen, &generator, dimension)?;
            let starts = world.starts(x, z)?;
            let references = world.references(x, z)?;
            compare_piece_tags(&java, &starts, (seed, x, z), stats)?;
            RowData {
                starts: (*starts).clone(),
                references,
            }
        }
        None => {
            let data = mc_bamboo_game::worldgen_structures::structure_data(&config, x, z)
                .map_err(|e| format!("game structure_data failed for ({seed},{x},{z}): {e}"))?;
            RowData {
                starts: (*data.starts).clone(),
                references: data.references,
            }
        }
    };

    // 起点：`(结构名, 结构件数)` 逐项比。
    let mut rust_starts: Vec<(String, usize)> = data
        .starts
        .by_structure
        .iter()
        .map(|(name, start)| {
            let n = match &start.pieces {
                mc_bamboo_worldgen::structure::pipeline::StartPieces::Layout(p) => p.len(),
                mc_bamboo_worldgen::structure::pipeline::StartPieces::Jigsaw(p) => p.len(),
                mc_bamboo_worldgen::structure::pipeline::StartPieces::Sparse(p) => p.len(),
            };
            (name.clone(), n)
        })
        .collect();
    rust_starts.sort();
    let want_starts = {
        let mut v = java.starts.clone();
        v.sort();
        v
    };
    stats.rows += 1;
    stats.comparisons += 1;
    stats.starts += rust_starts.len();
    if rust_starts != want_starts {
        push(
            stats,
            format!("({seed},{x},{z}) starts: ours {rust_starts:?} vs {want_starts:?}"),
        );
    }

    // 引用：`(结构名, packed 键)` 逐项比；`--break-self-test` 改坏一条。
    let mut rust_refs: Vec<(String, i64)> = data
        .references
        .iter()
        .flat_map(|(name, keys)| keys.iter().map(move |&key| (name.clone(), key)))
        .collect();
    rust_refs.sort();
    let mut want_refs = java.references.clone();
    want_refs.sort();
    if options.break_self_test && !options.beard_only {
        if let Some((_, key)) = rust_refs.first_mut() {
            *key = key.wrapping_add(1);
        } else {
            rust_refs.push(("minecraft:broken".to_owned(), 1));
        }
    }
    stats.comparisons += 1;
    stats.references += rust_refs.len();
    if rust_refs != want_refs {
        push(
            stats,
            format!("({seed},{x},{z}) references: ours {rust_refs:?} vs {want_refs:?}"),
        );
    }

    // 结构件包围盒：逐条比结构名、类型、六点盒。
    let mut rust_pieces: Vec<(String, String, [i32; 6])> = Vec::new();
    for (name, start) in &data.starts.by_structure {
        match &start.pieces {
            mc_bamboo_worldgen::structure::pipeline::StartPieces::Layout(pieces) => {
                for p in pieces {
                    rust_pieces.push((name.clone(), p.id.clone(), p.bb));
                }
            }
            mc_bamboo_worldgen::structure::pipeline::StartPieces::Jigsaw(pieces) => {
                for p in pieces {
                    rust_pieces.push((
                        name.clone(),
                        "minecraft:jigsaw".to_owned(),
                        [
                            p.bounding_box.min_x,
                            p.bounding_box.min_y,
                            p.bounding_box.min_z,
                            p.bounding_box.max_x,
                            p.bounding_box.max_y,
                            p.bounding_box.max_z,
                        ],
                    ));
                }
            }
            mc_bamboo_worldgen::structure::pipeline::StartPieces::Sparse(pieces) => {
                for p in pieces {
                    rust_pieces.push((
                        name.clone(),
                        p.piece_type.clone(),
                        [
                            p.bounding_box.min_x,
                            p.bounding_box.min_y,
                            p.bounding_box.min_z,
                            p.bounding_box.max_x,
                            p.bounding_box.max_y,
                            p.bounding_box.max_z,
                        ],
                    ));
                }
            }
        }
    }
    rust_pieces.sort();
    let mut want_pieces = java.pieces.clone();
    want_pieces.sort();
    stats.comparisons += 1;
    stats.pieces += rust_pieces.len();
    if options.dimension.is_none() {
        let beard = beard_in_reference_order(value, &config, x, z, &data.references)?;
        compare_beard(value, &beard, (seed, x, z), options, stats)?;
    }
    // 覆盖统计：跑一遍游戏里的完整流水线，报告这个区块实际放置的结构类型（只有主世界）。
    // Coverage: run the full game pipeline and report what was placed (overworld only).
    if options.dimension.is_none() && !options.beard_only {
        let pipeline = mc_bamboo_game::worldgen_features::game_pipeline(&config, x, z)
            .map_err(|e| format!("game_pipeline failed for ({seed},{x},{z}): {e}"))?;
        if !pipeline.placed_pieces.is_empty() {
            println!("  PLACED ({seed},{x},{z}): {:?}", pipeline.placed_pieces);
        }
    }
    if rust_pieces != want_pieces {
        let first = rust_pieces
            .iter()
            .zip(want_pieces.iter())
            .find(|(a, b)| a != b);
        push(
            stats,
            format!(
                "({seed},{x},{z}) pieces: ours {} vs {}; first diff {first:?}",
                rust_pieces.len(),
                want_pieces.len()
            ),
        );
    }
    Ok(())
}

// 官方的结构类型键来自 HashMap。同一类型内起点、结构件和连接点的顺序都参与比较。
// The outer structure map uses identity hashes. Compare every start, piece and
// junction in order within each type, using the observed traversal of the keys.
fn beard_in_reference_order(
    value: &Value,
    config: &WorldGenConfig,
    x: i32,
    z: i32,
    references: &mc_bamboo_worldgen::structure::References,
) -> Result<Beardifier, String> {
    use mc_bamboo_game::worldgen_structures::beardifier_for_chunk;

    let all = beardifier_for_chunk(config, x, z, references)?.unwrap_or_else(Beardifier::empty);
    let order: Vec<String> = serde_json::from_value(value["referenceOrder"].clone())
        .map_err(|e| format!("invalid structure reference order: {e}"))?;
    if order.iter().eq(references.keys()) {
        return Ok(all);
    }
    // 先核对按类型拼回的结果与一次收集全部引用完全一致，再按官方输入顺序重放。
    // Check the complete production result before replaying the official key order.
    let mut groups = std::collections::BTreeMap::new();
    for (name, keys) in references {
        let one = [(name.clone(), keys.clone())].into();
        let group = beardifier_for_chunk(config, x, z, &one)?.unwrap_or_else(Beardifier::empty);
        groups.insert(name, group);
    }
    if !groups
        .values()
        .flat_map(Beardifier::rigids)
        .eq(all.rigids())
        || !groups
            .values()
            .flat_map(Beardifier::junctions)
            .eq(all.junctions())
    {
        return Err(format!("({x},{z}) inconsistent Beardifier groups"));
    }
    let mut rigids = Vec::new();
    let mut junctions = Vec::new();
    for name in order {
        let group = groups
            .remove(&name)
            .ok_or_else(|| format!("({x},{z}) unexpected reference to {name}"))?;
        rigids.extend_from_slice(group.rigids());
        junctions.extend_from_slice(group.junctions());
    }
    let replay = Beardifier::from_parts(rigids, junctions);
    if !groups.is_empty() || replay.affected_box() != all.affected_box() {
        return Err(format!("({x},{z}) incomplete Beardifier groups"));
    }
    Ok(replay)
}

fn compare_beard(
    value: &Value,
    beard: &Beardifier,
    (seed, x, z): (i64, i32, i32),
    options: &Options,
    stats: &mut Stats,
) -> Result<(), String> {
    let expected = value.get("beard").ok_or("missing Beardifier inputs")?;
    let bounds = |b: Box3| [b.min_x, b.min_y, b.min_z, b.max_x, b.max_y, b.max_z];
    let mut rigids: Vec<_> = beard
        .rigids()
        .iter()
        .map(|piece| {
            let adjustment = match piece.terrain_adjustment {
                TerrainAdjustment::None => "none",
                TerrainAdjustment::Bury => "bury",
                TerrainAdjustment::BeardThin => "beard_thin",
                TerrainAdjustment::BeardBox => "beard_box",
                TerrainAdjustment::Encapsulate => "encapsulate",
            };
            (bounds(piece.box_), adjustment, piece.ground_level_delta)
        })
        .collect();
    if options.beard_only
        && options.break_self_test
        && stats.rigids == 0
        && let Some(first) = rigids.first_mut()
    {
        first.2 = first.2.wrapping_add(1);
    }
    let junctions: Vec<_> = beard
        .junctions()
        .iter()
        .map(|j| [j.source_x, j.source_ground_y, j.source_z])
        .collect();
    stats.rigids += rigids.len();
    stats.junctions += junctions.len();
    stats.empty_beards += usize::from(beard.affected_box().is_none());
    for (key, ours) in [
        ("rigids", serde_json::json!(rigids)),
        ("junctions", serde_json::json!(junctions)),
        (
            "affected",
            serde_json::json!(beard.affected_box().map(bounds)),
        ),
    ] {
        stats.comparisons += 1;
        let official = expected
            .get(key)
            .ok_or_else(|| format!("missing beard.{key}"))?;
        if &ours != official {
            push(
                stats,
                format!("({seed},{x},{z}) beard.{key}: ours {ours} vs {official}"),
            );
        }
    }
    Ok(())
}

/// 官方带真实 Beardifier 的 CARVERS 方块 vs 游戏 `game_pipeline` 的中心方块，逐格比。
/// Compare official Beardifier-terrain blocks against the game pipeline's center.
fn on_terrain(value: &Value, options: &Options, stats: &mut Stats) -> Result<(), String> {
    let seed = value
        .get("seed")
        .and_then(Value::as_i64)
        .ok_or("missing seed")?;
    let x = value.get("x").and_then(Value::as_i64).ok_or("missing x")? as i32;
    let z = value.get("z").and_then(Value::as_i64).ok_or("missing z")? as i32;
    let palette: Vec<String> = value
        .get("palette")
        .and_then(Value::as_array)
        .ok_or("missing palette")?
        .iter()
        .map(|v| v.as_str().unwrap_or("").to_owned())
        .collect();
    let indices: Vec<i64> = value
        .get("blocks")
        .and_then(Value::as_array)
        .ok_or("missing blocks")?
        .iter()
        .map(|v| v.as_i64().ok_or("bad block index"))
        .collect::<Result<Vec<_>, _>>()?;
    let config = WorldGenConfig {
        seed,
        level_type: LevelType::Normal,
        ..WorldGenConfig::default()
    };
    let pipeline = mc_bamboo_game::worldgen_features::game_pipeline(&config, x, z)
        .map_err(|e| format!("game_pipeline failed for ({seed},{x},{z}): {e}"))?;
    // game_pipeline 返回的是跑完 FEATURES 的方块；terrain 阶段对拍只比 CARVERS，
    // 因此这里用同一份 `generate_chunk_with_beardifier` 重新生成 CARVERS 快照。
    let refs = mc_bamboo_game::worldgen_structures::structure_references_stage(&config, x, z)?;
    let beard = mc_bamboo_game::worldgen_structures::beardifier_for_chunk(&config, x, z, &refs)?;
    let ours =
        mc_bamboo_game::worldgen::generate_chunk_with_beardifier(&config, x, z, beard.as_ref())?;
    let density = value
        .get("density")
        .and_then(Value::as_array)
        .ok_or("missing density")?;
    let min_y = value
        .get("min_y")
        .and_then(Value::as_i64)
        .ok_or("missing min_y")? as i32;
    if density.len() != ours.blocks.len() * 256 || indices.len() != density.len() {
        return Err(format!("incomplete terrain for ({seed},{x},{z})"));
    }
    let (origin_x, origin_z) = (x * 16, z * 16);
    stats.terrain_chunks += 1;
    let mut differences = 0usize;
    for (y, layer) in ours.blocks.iter().enumerate() {
        for x in 0..16 {
            for z in 0..16 {
                let index = y * 256 + x * 16 + z;
                let bx = origin_x + x as i32;
                let by = min_y + y as i32;
                let bz = origin_z + z as i32;
                let expected = density[index].as_u64().ok_or("bad density bits")?;
                let actual = beard.as_ref().map_or(0.0, |b| b.sample_value(bx, by, bz));
                stats.density_samples += 1;
                stats.nonzero_samples += usize::from(expected != 0);
                if u64::from(actual.to_bits()) != expected {
                    push(
                        stats,
                        format!(
                            "({seed},{bx},{by},{bz}) density: {:08x} vs {expected:08x}",
                            actual.to_bits()
                        ),
                    );
                }
                let state = u32::from(layer[x * 16 + z]);
                let name = mc_bamboo_data::block_of_state(state)
                    .map(|b| b.name)
                    .unwrap_or("minecraft:air");
                let official = palette
                    .get(indices[index] as usize)
                    .map(String::as_str)
                    .unwrap_or("");
                // 官方调色板是 `Block{name[props]}`，地形只放默认状态，按名字比。
                let official_name = official
                    .strip_prefix("Block{")
                    .and_then(|s| s.split_once('}').map(|(n, _)| n))
                    .unwrap_or(official);
                stats.terrain_blocks += 1;
                if options.break_self_test && index == 0 {
                    if official_name != "minecraft:broken" {
                        differences += 1;
                    }
                } else if official_name != name {
                    differences += 1;
                    if stats.mismatches.len() < 8 {
                        stats.mismatches.push(format!(
                            "({seed},{bx},{by},{bz}) terrain: game {name} vs {official_name}"
                        ));
                    }
                }
            }
        }
    }
    let _ = &pipeline;
    if differences > 0 && stats.mismatches.len() < 8 && !options.break_self_test {
        stats.mismatches.push(format!(
            "({seed},{x},{z}) terrain: {differences} block mismatches"
        ));
    }
    Ok(())
}

fn push(stats: &mut Stats, message: String) {
    if stats.mismatches.len() < 256 {
        stats.mismatches.push(message);
    }
}

/// 一行要比的起点和引用（游戏层或维度结构状态）。
/// The starts and references one row compares against.
struct RowData {
    starts: mc_bamboo_worldgen::structure::pipeline::WorldStructureStarts,
    references: mc_bamboo_worldgen::structure::References,
}

/// `--dimension`：每个结构件的完整 `createTag` 和 Bamboo 存档编码逐条比（键排序后）。
/// `--dimension`: compare every piece's full `createTag` with Bamboo's save encoding.
fn compare_piece_tags(
    java: &JavaRow,
    starts: &mc_bamboo_worldgen::structure::pipeline::WorldStructureStarts,
    (seed, x, z): (i64, i32, i32),
    stats: &mut Stats,
) -> Result<(), String> {
    use mc_bamboo_worldgen::structure::{pipeline::StartPieces, save::SavePiece};
    let mut ours: Vec<(String, String)> = Vec::new();
    for (name, start) in &starts.by_structure {
        let saves: Vec<SavePiece> = match &start.pieces {
            StartPieces::Layout(pieces) => pieces.iter().map(SavePiece::from_layout).collect(),
            StartPieces::Jigsaw(pieces) => pieces
                .iter()
                .map(|piece| piece.to_full_save_piece())
                .collect::<Result<_, _>>()?,
            StartPieces::Sparse(pieces) => pieces.iter().map(SavePiece::from_piece).collect(),
        };
        for save in saves {
            ours.push((name.clone(), canonical_tag(&save.to_tag()).to_snbt()));
        }
    }
    let mut want = java.tags.clone();
    ours.sort();
    want.sort();
    stats.piece_tags += want.len();
    if ours != want {
        let first = ours.iter().zip(want.iter()).find(|(a, b)| a != b);
        push(
            stats,
            format!(
                "({seed},{x},{z}) piece tags: ours {} vs {}; first diff {first:?}",
                ours.len(),
                want.len()
            ),
        );
    }
    Ok(())
}

fn parse_row(value: &Value) -> Result<JavaRow, String> {
    let mut row = JavaRow {
        starts: Vec::new(),
        references: Vec::new(),
        pieces: Vec::new(),
        tags: Vec::new(),
    };
    for entry in value
        .get("starts")
        .and_then(Value::as_array)
        .ok_or("missing starts")?
    {
        let pair = entry.as_array().ok_or("start is not an array")?;
        row.starts.push((
            pair[0].as_str().ok_or("bad start name")?.to_owned(),
            pair[1].as_u64().ok_or("bad start count")? as usize,
        ));
    }
    for entry in value
        .get("references")
        .and_then(Value::as_array)
        .ok_or("missing references")?
    {
        let pair = entry.as_array().ok_or("reference is not an array")?;
        row.references.push((
            pair[0].as_str().ok_or("bad reference name")?.to_owned(),
            pair[1].as_i64().ok_or("bad packed key")?,
        ));
    }
    for entry in value
        .get("pieces")
        .and_then(Value::as_array)
        .ok_or("missing pieces")?
    {
        let item = entry.as_array().ok_or("piece is not an array")?;
        let bb: [i32; 6] = (2..8)
            .map(|i| -> Result<i32, String> { Ok(item[i].as_i64().ok_or("bad bb")? as i32) })
            .collect::<Result<Vec<_>, _>>()?
            .try_into()
            .map_err(|_| "bad bb length".to_owned())?;
        row.pieces.push((
            item[0].as_str().ok_or("bad piece structure")?.to_owned(),
            item[1].as_str().ok_or("bad piece type")?.to_owned(),
            bb,
        ));
        if let Some(text) = item.get(8).and_then(Value::as_str) {
            let tag = mc_bamboo_nbt::parse_snbt(text)
                .map_err(|e| format!("bad piece tag {text}: {e}"))?;
            row.tags.push((
                item[0].as_str().ok_or("bad piece structure")?.to_owned(),
                canonical_tag(&tag).to_snbt(),
            ));
        }
    }
    Ok(row)
}
