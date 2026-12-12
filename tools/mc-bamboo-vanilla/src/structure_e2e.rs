//! `structure-e2e`：带结构的整块端到端对拍。
//!
//! 用一组固定的 `(seed, cx, cz)` 让官方 `ChunkgenOracle.java --structures` 和游戏侧
//! `game_features_with_mask` 在**完全相同的坐标**上跑完整 FEATURES（结构件 + 地物 +
//! Beardifier 地形），逐方块比 3×3 九宫格。每个查询都来自 `structure-pipeline` 已确认
//! 的起点 / 引用区块，覆盖表见 `docs/worldgen-structures-e2e.md`。
//!
//! Structured end-to-end oracle: a fixed `(seed, cx, cz)` set drives vanilla
//! `ChunkgenOracle.java --structures` and the game's `game_features_with_mask` over
//! identical coordinates, comparing the full 3x3 window after FEATURES.

use std::{fs, path::Path, process::Command};

/// `(种子, 中心区块 X, 中心区块 Z)`。
/// 前 28 行和 `structure-pipeline` 的查询集一致：起点区块 + 被引用区块；后面是为
/// 稀有结构补的定点。每条都必须在干净跑里 0 不一致。
const QUERIES: &[(i64, i32, i32)] = &[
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
    (0, 0, 0),
    (1, 0, 0),
    (1, 34, 34),
    (-1, 100, -100),
    (123456789, 12, -7),
    (123456789, -500, 300),
    (-98765432123, 7, -13),
    // 按结构类型补的起点区块 / 被引用区块（见 docs/worldgen-structures-e2e.md）。
    // 村庄五种、前哨、古城、古迹废墟、沙漠神殿、雪屋、要塞等。
    (42, -383, -289), // village_plains
    (42, -366, -319), // village_desert
    (42, -393, -227), // village_savanna
    (42, 364, -29),   // village_snowy
    (42, -351, 378),  // village_taiga
    (42, -379, -303), // pillager_outpost
    (42, -165, 80),   // ancient_city
    (42, -405, 273),  // trail_ruins
    (42, 208, -305),  // igloo
    (42, 40, 55),     // shipwreck_beached
    (42, -19, 11),    // ruined_portal_swamp
    (42, -14, 21),    // abandoned_camp_swamp
    // 沙漠神殿起点、要塞起点（与矿井重叠，`MineShaftPiece.canBeReplaced` 保住
    // 先放的支撑柱）和它们的被引用邻区块。
    // Desert-pyramid and stronghold starts (the latter overlaps a mineshaft whose
    // `canBeReplaced` keeps earlier support pillars) plus referenced neighbours.
    (42, -375, -22), // desert_pyramid start
    (42, -374, -22), // desert_pyramid referenced neighbour
    (42, -121, 96),  // stronghold start + mineshaft
    (42, -121, 97),  // stronghold referenced neighbour
    (42, -120, 96),  // stronghold referenced neighbour
    // 按 `random_spread` 电位起点定位找到的四种稀有结构起点。
    // Rare-structure starts located via the official `random_spread` planner.
    (42, -6380, -6052), // woodland_mansion
    (42, -6380, -2374), // woodland_mansion (second layout)
    (42, -12, -148),    // ocean_monument
    (42, 49, -11),      // ocean_monument (second layout)
    (42, -85, 180),     // jungle_temple
    (42, 3, 10),        // ocean_ruin_cold
    (42, -32, -79),     // ocean_ruin_warm
    // 海底遗迹真的放下可疑的沙砾并带战利品表 / 种子（5 个刷扫 + 1 个箱子）。
    // Ocean ruin pieces that actually place suspicious gravel with loot tables
    // and seeds (5 brushable blocks + 1 chest).
    (42, -50, -197),
    // 三个海底遗迹件互相覆盖：后放的件把前一个件的可疑的沙砾换成普通沙砾，方块实体
    // 必须随 `WorldGenRegion.setBlock` → `removeBlockEntity` 一起消失（6 个刷扫 + 1 个箱子）。
    // Three overlapping ocean-ruin pieces: a later piece replaces an earlier piece's
    // suspicious gravel with plain gravel, and the block entity must disappear with it
    // via `WorldGenRegion.setBlock` → `removeBlockEntity` (6 brushable + 1 chest).
    (42, 67, -236),
    // 沙漠水井（`--scan-desert-well 42 300` 找到的候选之一）：井体模板 + 两次
    // `randomly_selected` 的可疑的沙子与它们的战利品表 / 种子。紧挨着的区块放一个
    // 化石；最后一个区块带地牢的箱子与刷怪笼方块实体。
    // A desert well (one of the `--scan-desert-well 42 300` candidates): the well
    // template plus two `randomly_selected` suspicious sands with loot tables / seeds.
    // The next chunk places a fossil; the last has a dungeon chest and spawner.
    (42, -267, -276), // desert_well
    (42, -267, -277), // fossil
    (42, -267, -186), // monster_room block entities
    // 矿井件落在深暗之域（`MINESHAFT_BLOCKING`）：`isInInvalidLocation` 整件跳过。
    // Mineshaft pieces in the deep dark (`MINESHAFT_BLOCKING`): `isInInvalidLocation`
    // skips the whole piece.
    (42, -145, 76),
    (42, -155, 96),
    // 针叶林村庄的拼图 `final_state` 只写了一部分属性（`cobblestone_stairs[facing=south]`）。
    // A taiga-village jigsaw whose `final_state` lists only some properties.
    (42, -159, 84),
    // 平原村庄的干草堆和后续花草共用随机源。
    // Plains village hay piles and flowers share a random source.
    (0, 890646, 484312),
    // 废弃营地的箱子模板同时带物品栏与战利品表。
    // The abandoned camp chest template carries both inventory and loot data.
    (-1, 322, -197),
];

/// 已定位但尚未修好的整块差异，用 `--known-gaps` 单独跑，不进默认干净跑。
/// Known-but-unfixed whole-chunk gaps, run with `--known-gaps`; the default clean
/// run excludes them.
/// 当前没有已知差异。
/// No known gaps at the moment.
const KNOWN_GAPS: &[(i64, i32, i32)] = &[];

/// 实体所在的区块常常不是结构起点。试炼密室和下界要塞取实际放刷怪笼的区块。
/// Entity chunks often differ from starts. Use actual spawner chunks for trials and fortresses.
const OVERWORLD_MOBS: &[(i64, i32, i32)] = &[
    (2, -26, 15),       // villagers, cats, iron golem
    (42, -383, -290),   // child
    (42, 23, -173),     // nitwit
    (42, -380, -302),   // outpost cage
    (42, -6380, -6053), // mansion
    (0, -71, -16),      // monument
    (0, 28, 21),        // 海底废墟。 Ocean ruin.
    (42, -17, 22),      // swamp hut
    (42, 18, 9),        // breeze spawner
    (42, 208, -306),
    (42, 336, -55),
    (42, -367, -320),
    (42, -395, -229),
    (42, -351, 378),
    (42, 364, -29),
    (42, -384, -289),
    (42, 3, -367),
    (42, -6382, -6052),
    (42, -6380, -6055),
    (42, -6379, -2375),
    (42, -6379, -2374),
    (42, 119, -126),
    (7, 6, -501),
    (7, 1, 393),
    (7, 49, 38),
    (7, 50, 38),
    (7, 38, 107),
    (7, 102, -533),
    (7, 101, -533),
];

const NETHER_MOBS: &[(i64, i32, i32)] = &[
    (42, -2, 0),   // blaze spawner
    (1, 19, -361), // hoglin
    (1, 12, -2),
    (1, 12, 0),
    (1, 12, 2),
    (1, 13, -2),
    (1, 13, 0),
    (1, 20, -426),
    (1, 20, -427),
    (1, 19, -360),
    (1, -2, -335),
    (1, -1, -333),
    (1, 1, -37),
    (1, -1, -37),
];

const END_MOBS: &[(i64, i32, i32)] = &[
    (42, 3, -115),
    (42, 0, -115),
    (42, 5, -115),
    (42, -1, -73),
    (42, 6, 145),
    (42, 13, 149),
    (42, 3, 203),
    (42, 25, -158),
];

/// 建造模板实体时异常会被吞掉，不能把两边都空的样本当作覆盖。
/// Template creation swallows exceptions. An empty result on both sides is no coverage.
pub(super) fn check_mob_sample(
    config: &mc_bamboo_game::WorldGenConfig,
    x: i32,
    z: i32,
    kinds: &[String],
    value: &serde_json::Value,
) -> Result<(), String> {
    use mc_bamboo_core::DimId::{End, Nether, Overworld};
    let case = (config.dimension, config.seed, x, z);
    let expected: &[&str] = match case {
        (Overworld, 2, -26, 15) => &["villager/adult/none", "cat", "iron_golem"],
        (Overworld, 42, -383, -290) => &["villager/child/none"],
        (Overworld, 42, 23, -173) => &["villager/adult/nitwit"],
        (Overworld, 42, -380, -302) => &["allay"],
        (Overworld, 42, -6380, -6053) => &["evoker", "vindicator"],
        (Overworld, 0, -71, -16) => &["elder_guardian"],
        (Overworld, 0, 28, 21) => &["drowned"],
        (Overworld, 42, -17, 22) | (Overworld, 42, 119, -126) => &["witch", "cat"],
        (Overworld, 42, 208, -306) | (Overworld, 42, 336, -55) => {
            &["villager/adult/cleric", "zombie_villager"]
        }
        (Overworld, 42, 3, -367) | (Overworld, 7, 6, -501) => &["zombie_villager"],
        (Overworld, 42, -6382, -6052) => &["vindicator"],
        (Overworld, 42, -6380, -6055) => &["evoker", "vindicator"],
        (Overworld, 42, -6379, -2375 | -2374) => &["allay", "vindicator"],
        (Overworld, 42, -367, -320) | (Overworld, 7, 102, -533) => {
            &["villager/adult/none", "camel", "iron_golem"]
        }
        (Overworld, 7, 38, 107) => &["villager/child/none"],
        (Overworld, 42, 364, -29) => &["villager/child/none", "iron_golem", "cat"],
        (Overworld, 42, -395, -229)
        | (Overworld, 42, -351, 378)
        | (Overworld, 42, -384, -289)
        | (Overworld, 7, 1, 393)
        | (Overworld, 7, 49 | 50, 38)
        | (Overworld, 7, 101, -533) => &["villager/adult/none", "cat"],
        (Nether, 1, 19, -361) => &["hoglin"],
        (Nether, 1, 20, -427) => &["hoglin", "piglin", "piglin_brute"],
        (Nether, 1, 12, -2)
        | (Nether, 1, 13, -2 | 0)
        | (Nether, 1, 20, -426)
        | (Nether, 1, 19, -360)
        | (Nether, 1, -1, -333)
        | (Nether, 1, 1 | -1, -37) => &["piglin", "piglin_brute"],
        (Nether, 1, 12, 0 | 2) | (Nether, 1, -2, -335) => &["piglin"],
        (End, ..) if END_MOBS.contains(&(config.seed, x, z)) => &["shulker"],
        _ => &[],
    };
    for kind in expected {
        if !kinds.iter().any(|got| got == kind) {
            return Err(format!("{case:?} missing {kind}: {kinds:?}"));
        }
    }
    let spawner = match case {
        (Overworld, 42, 18, 9) => Some("minecraft:trial_chamber/breeze/normal"),
        (Nether, 42, -2, 0) => Some("minecraft:blaze"),
        _ => None,
    };
    if let Some(expected) = spawner {
        let found = value["chunks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|chunk| chunk["block_entities"].as_array())
            .flatten()
            .any(|row| row[3].as_str().is_some_and(|s| s.contains(expected)));
        if !found {
            return Err(format!("{case:?} missing spawner {expected}"));
        }
    }
    Ok(())
}

const USAGE: &str = "usage: structure-e2e <java> [--break-self-test] [--break-structure KIND] \
     [--structure-types IDS] [--show N] [--known-gaps] [--mobs overworld|nether|end] [--chunks-file FILE] \
     | structure-e2e <java> --scan-desert-well SEED RADIUS";

#[derive(Debug)]
struct Options {
    show: usize,
    break_self_test: bool,
    /// 改坏确认：跳过这个结构类型 ID 的结构件放置。
    break_structure: Option<String>,
    /// 只跑已知差异区块，供继续排查用。
    known_gaps: bool,
    mobs: Option<String>,
    /// 用外部 `seed cx cz` 文件代替内置查询集（诊断新区块用）。
    /// Use an external `seed cx cz` file instead of the built-in query set.
    chunks_file: Option<String>,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut show = 8_usize;
        let mut break_self_test = false;
        let mut break_structure = None;
        let mut known_gaps = false;
        let mut chunks_file = None;
        let mut mobs = None;
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--show" => show = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?,
                "--break-self-test" => break_self_test = true,
                "--break-structure" => {
                    break_structure = Some((*args.next().ok_or(USAGE)?).to_owned());
                }
                // 只做诊断筛选时用的占位参数；当前查询集固定，两边都跑全部结构。
                "--structure-types" => {
                    let _ = args.next().ok_or(USAGE)?;
                }
                "--known-gaps" => known_gaps = true,
                "--mobs" => {
                    let dimension = *args.next().ok_or(USAGE)?;
                    if !matches!(dimension, "overworld" | "nether" | "end") {
                        return Err(USAGE.to_owned());
                    }
                    mobs = Some(dimension.to_owned());
                }
                "--chunks-file" => {
                    chunks_file = Some((*args.next().ok_or(USAGE)?).to_owned());
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(Self {
            show,
            break_self_test,
            break_structure,
            known_gaps,
            mobs,
            chunks_file,
        })
    }
}

/// 写查询文件并调 `gen-world --through features --structures`。
pub fn run(mut command: Command, queries_path: &Path, options: &[&str]) -> Result<(), String> {
    if let ["--scan-desert-well", seed, radius] = options {
        let seed = seed.parse().map_err(|_| USAGE)?;
        let radius = radius.parse().map_err(|_| USAGE)?;
        return scan_desert_well(seed, radius);
    }
    let parsed = Options::parse(options)?;
    let queries: &[(i64, i32, i32)] = if parsed.known_gaps {
        if KNOWN_GAPS.is_empty() {
            println!("structure-e2e: no known gaps");
            return Ok(());
        }
        KNOWN_GAPS
    } else if parsed.mobs.as_deref() == Some("nether") {
        NETHER_MOBS
    } else if parsed.mobs.as_deref() == Some("end") {
        END_MOBS
    } else if parsed.mobs.is_some() {
        OVERWORLD_MOBS
    } else {
        QUERIES
    };
    if let Some(path) = &parsed.chunks_file {
        let text =
            fs::read_to_string(path).map_err(|e| format!("cannot read chunks file {path}: {e}"))?;
        let rows: Vec<(i64, i32, i32)> = text
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() != 3 {
                    return Err(format!("bad chunks file line: {line}"));
                }
                Ok((
                    parts[0].parse().map_err(|_| format!("bad seed: {line}"))?,
                    parts[1].parse().map_err(|_| format!("bad x: {line}"))?,
                    parts[2].parse().map_err(|_| format!("bad z: {line}"))?,
                ))
            })
            .collect::<Result<_, String>>()?;
        let text = rows
            .iter()
            .map(|(seed, x, z)| format!("{seed} {x} {z}\n"))
            .collect::<String>();
        fs::write(queries_path, &text).map_err(|e| format!("cannot write queries: {e}"))?;
    } else {
        let text = queries
            .iter()
            .map(|(seed, x, z)| format!("{seed} {x} {z}\n"))
            .collect::<String>();
        fs::write(queries_path, &text).map_err(|e| format!("cannot write queries: {e}"))?;
    }
    let mut forwarded = vec![
        "--through".to_owned(),
        "features".to_owned(),
        "--structures".to_owned(),
        "--show".to_owned(),
        parsed.show.to_string(),
    ];
    if let Some(dimension) = parsed.mobs {
        forwarded.push("--structure-mobs".to_owned());
        if dimension != "overworld" {
            forwarded.extend(["--dimension".to_owned(), dimension]);
        }
    }
    if parsed.break_self_test {
        forwarded.push("--break-self-test".to_owned());
    }
    if let Some(kind) = &parsed.break_structure {
        forwarded.push("--break-structure".to_owned());
        forwarded.push(kind.clone());
    }
    let _ = &mut command;
    crate::gen_world::run_with_queries(command, &as_refs(&forwarded), Some(queries_path))
}

fn as_refs(values: &[String]) -> Vec<&str> {
    values.iter().map(String::as_str).collect()
}

/// 找沙漠水井候选区块：只算 `desert_well` 放置链里便宜的前两步——
/// `setFeatureSeed(decorationSeed, index, 4)` 之后的 `rarity_filter`
/// （`nextFloat() < 1/1000`）和 `in_square`（两次 `nextInt(16)`），再看候选点那一列
/// 地表附近的 quart 群系里有没有沙漠。后面的高度图 / 方块谓词 / `BiomeFilter`
/// 交给整块对拍判定，这里只打印 `seed cx cz` 行给 `--chunks-file`。
///
/// Locate desert-well candidate chunks with only the cheap head of the `desert_well`
/// placement chain: `rarity_filter` (`nextFloat() < 1/1000`) after
/// `setFeatureSeed(decorationSeed, index, 4)` and `in_square` (two `nextInt(16)`),
/// then require a desert quart cell near the surface of that column. The heightmap,
/// block predicate and `BiomeFilter` are left to the whole-chunk oracle; this only
/// prints `seed cx cz` lines for `--chunks-file`.
fn scan_desert_well(seed: i64, radius: i32) -> Result<(), String> {
    use mc_bamboo_worldgen::random::{Algorithm, WorldgenRandom};

    const STEP: usize = 4;
    let worldgen = mc_bamboo_worldgen::Worldgen::load()?;
    let generator = mc_bamboo_worldgen::chunk::Generator::new(&worldgen, seed)?;
    let registry = generator.feature_registry();
    let placed = registry
        .placed_id("minecraft:desert_well")
        .ok_or("no minecraft:desert_well placed feature")?;
    let index = registry
        .step_index(STEP, placed)
        .ok_or("desert_well is not in step 4")?;
    let random = WorldgenRandom::new(Algorithm::Xoroshiro.new_instance(0));
    let mut found = 0_u32;
    for cz in -radius..=radius {
        for cx in -radius..=radius {
            let decoration = random.set_decoration_seed(seed, cx * 16, cz * 16);
            random.set_feature_seed(decoration, index as i32, STEP as i32);
            if random.next_float() >= 1.0 / 1000.0 {
                continue;
            }
            let x = cx * 16 + random.next_int(16);
            let z = cz * 16 + random.next_int(16);
            let names = generator.column_biome_names(x >> 2, z >> 2, 14, 24)?;
            if names.iter().any(|name| name == "minecraft:desert") {
                println!("{seed} {cx} {cz}");
                found += 1;
            }
        }
    }
    eprintln!("structure-e2e: {found} desert_well candidates");
    Ok(())
}
