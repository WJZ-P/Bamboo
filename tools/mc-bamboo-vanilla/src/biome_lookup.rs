//! `biome-lookup`：游戏层的 `Level.getBiome(pos)` 和官方 `ServerLevel.getBiome` 逐格对拍。
//!
//! `BiomeLookupOracle.java` 每个种子挑几个窗口（5×5 区块里至少三种地表群系，第三个窗口起
//! 在世界边界附近），用官方 `createBiomes` 生成窗口里除两个洞以外的区块，在 Unsafe 造的
//! `ServerLevel` 上问 `getBiome`：已加载区块读调色板，洞和外圈走 `getUncachedNoiseBiome`。
//! Bamboo 侧用正式流水线的 `biomes` 阶段生成同一批区块（`generated_biome_store`），装进
//! 已加载模式的区块表，再用游戏里那份 [`LevelBiomes`] 逐格查，名字逐个比较，0 不一致才算过。
//! 统计里另外报告：走「区块没加载」那条路的格数、插值选到的 quart 和这一格自己的 quart
//! （已加载时）群系不同的格数（群系交界）、高度在世界外的格数。没加载那条路查 R 树时平局
//! 选哪条取决于这条线程之前的查询（`lastResult`），两边都在每个窗口的查询开始前清空、按
//! 同样的 y → x → z 顺序查。生成期另比中心区块西北角 6×6 格的实际取样坐标和单点群系。
//! `--break-self-test` 故意改坏一格，确认比较会失败。
//!
//! `biome-lookup`: compare the game-side `Level.getBiome(pos)` with vanilla
//! `ServerLevel.getBiome` cell by cell. `BiomeLookupOracle.java` picks windows per seed
//! (at least three surface biomes in a 5x5 chunk area; from the third window on near the
//! world border), generates the window's chunks except two holes with the official
//! `createBiomes`, and asks `getBiome` on an Unsafe-built `ServerLevel`. Bamboo generates
//! the same chunks through the production `biomes` stage, installs them in a loaded-mode
//! chunk table and queries every cell with the game's [`LevelBiomes`]; names must match
//! everywhere. Ties on the unloaded path depend on the thread's earlier queries
//! (`lastResult`), so both sides clear it before each window and query in the same
//! y → x → z order. The summary also counts cells that took the unloaded-chunk path, cells
//! where interpolation picked a quart with another biome than the cell's own quart (biome
//! borders) and cells outside the world height. `--break-self-test` corrupts one cell to
//! confirm the comparison fails. For world generation, also compare the actual quart and
//! single-point biome in a 6×6 patch around the northwest corner of the center chunk.

use std::process::Command;

use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::registries::biome;
use mc_bamboo_game::{
    biome_lookup::{LevelBiomes, generated_biome_store, reset_uncached_biome_state, zoom_seed},
    world_options::{LevelType, WorldGenConfig},
};
use mc_bamboo_worldgen::biome_manager::fiddled_corner;
use serde::Deserialize;
use serde_json::Value;

const USAGE: &str = "usage: biome-lookup <java> [--seeds N] [--windows N] [--salt S] [--show N] \
     [--level-type normal|large_biomes|amplified] [--break-self-test]";
const DEFAULT_SHOW: usize = 8;
/// 和 Java 那边的字母表一致：每格一个字符，是群系名表的下标。
/// Matches the Java alphabet: one character per cell, an index into the palette.
const ALPHABET: &str = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const MIN_Y: i32 = mc_bamboo_world::MIN_Y;
const MAX_Y: i32 = mc_bamboo_world::MIN_Y + mc_bamboo_world::WORLD_HEIGHT - 1;

#[derive(Debug)]
struct Options {
    forwarded: Vec<String>,
    show: usize,
    level_type: LevelType,
    settings_bare: &'static str,
    break_self_test: bool,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            forwarded: Vec::new(),
            show: DEFAULT_SHOW,
            level_type: LevelType::Normal,
            settings_bare: "overworld",
            break_self_test: false,
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--seeds" | "--windows" | "--salt" => {
                    let value = args.next().ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend([arg.to_owned(), (*value).to_owned()]);
                }
                "--show" => {
                    options.show = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
                }
                "--level-type" => {
                    let value = args.next().ok_or(USAGE)?;
                    let level = LevelType::from_level_id(value)
                        .filter(|level| !level.is_flat())
                        .ok_or(USAGE)?;
                    let bare = level
                        .settings_id()
                        .and_then(|id| id.strip_prefix("minecraft:"))
                        .ok_or(USAGE)?;
                    options.level_type = level;
                    options.settings_bare = bare;
                    options
                        .forwarded
                        .extend(["--settings".to_owned(), bare.to_owned()]);
                }
                "--break-self-test" => options.break_self_test = true,
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

#[derive(Debug, Default)]
struct Stats {
    seeds: Vec<i64>,
    windows: u64,
    cells: u64,
    /// 插值选到的 quart 所在区块没加载，走了 `getUncachedNoiseBiome`。
    /// The chosen quart's chunk was not loaded: `getUncachedNoiseBiome`.
    unloaded: u64,
    /// 插值选到的 quart 的群系和这一格自己所在 quart 的群系不同。
    /// The interpolated biome differs from the cell's own quart biome.
    interpolated_differs: u64,
    /// 高度在世界外（低于最低层或高于最高层）。 / Outside the world height.
    outside_height: u64,
    region_samples: u64,
    biomes_seen: std::collections::BTreeSet<String>,
    mismatches: Vec<String>,
    mismatch_count: u64,
}

/// 启动官方 `BiomeLookupOracle.java`，逐窗口、逐格比较群系。
/// Launch the official `BiomeLookupOracle.java` and compare every cell of every window.
pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    let output = command
        .args(&options.forwarded)
        .output()
        .map_err(|error| format!("cannot run java: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "BiomeLookupOracle.java failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| format!("oracle stdout is not UTF-8: {error}"))?;

    let mut stats = Stats::default();
    let mut first = true;
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let value: Value =
            serde_json::from_str(line).map_err(|error| format!("bad oracle line: {error}"))?;
        compare_window(
            &value,
            &options,
            options.break_self_test && first,
            &mut stats,
        )?;
        first = false;
    }
    stats.seeds.dedup();

    println!(
        "biome-lookup ({}): {} seeds, {} windows, {} cells; unloaded path {}, interpolation \
         differs from the cell's quart {}, outside the world height {}, {} biomes seen; \
         world-generation quart and biome samples {}; {} mismatches",
        options.settings_bare,
        stats.seeds.len(),
        stats.windows,
        stats.cells,
        stats.unloaded,
        stats.interpolated_differs,
        stats.outside_height,
        stats.biomes_seen.len(),
        stats.region_samples,
        stats.mismatch_count
    );
    for mismatch in stats.mismatches.iter().take(options.show) {
        println!("  {mismatch}");
    }
    if stats.windows == 0 {
        return Err("the oracle produced no windows".to_owned());
    }
    if stats.mismatch_count > 0 {
        return Err(format!(
            "{} cells disagree with vanilla getBiome",
            stats.mismatch_count
        ));
    }
    Ok(())
}

fn compare_window(
    value: &Value,
    options: &Options,
    corrupt_one: bool,
    stats: &mut Stats,
) -> Result<(), String> {
    if value.get("type").and_then(Value::as_str) != Some("window") {
        return Err("unexpected oracle line type".to_owned());
    }
    let seed = value
        .get("seed")
        .and_then(Value::as_i64)
        .ok_or("window line missing seed")?;
    let settings = value
        .get("settings")
        .and_then(Value::as_str)
        .ok_or("window line missing settings")?;
    if settings != options.settings_bare {
        return Err(format!(
            "oracle used settings {settings}, expected {}",
            options.settings_bare
        ));
    }
    let loaded: Vec<ChunkPos> = value
        .get("loaded")
        .and_then(Value::as_array)
        .ok_or("window line missing loaded")?
        .iter()
        .map(|pair| {
            let x = pair.get(0).and_then(Value::as_i64);
            let z = pair.get(1).and_then(Value::as_i64);
            match (x, z) {
                (Some(x), Some(z)) => Ok(ChunkPos::new(x as i32, z as i32)),
                _ => Err("bad loaded chunk".to_owned()),
            }
        })
        .collect::<Result<_, _>>()?;
    let bounds = int_list(value, "bounds")?;
    let [min_x, max_x, min_z, max_z] = bounds[..] else {
        return Err("bounds must have four entries".to_owned());
    };
    let ys = int_list(value, "ys")?;
    let palette: Vec<&str> = value
        .get("palette")
        .and_then(Value::as_array)
        .ok_or("window line missing palette")?
        .iter()
        .map(|name| name.as_str().ok_or("palette entry is not a string"))
        .collect::<Result<_, _>>()?;
    let cells = value
        .get("cells")
        .and_then(Value::as_str)
        .ok_or("window line missing cells")?
        .as_bytes();
    let expected = ys.len() * (max_x - min_x + 1) as usize * (max_z - min_z + 1) as usize;
    if cells.len() != expected {
        return Err(format!(
            "window has {} cells, expected {expected}",
            cells.len()
        ));
    }

    let config = WorldGenConfig {
        seed,
        level_type: options.level_type,
        ..WorldGenConfig::default()
    };
    let store = generated_biome_store(&config, &loaded)?;
    let biomes = LevelBiomes::new(&store, &config);
    // 官方那边在这个窗口的查询开始前清掉了 R 树的 `lastResult`，这边也从空状态开始。
    // Vanilla cleared the R-tree `lastResult` before this window's queries; start empty too.
    reset_uncached_biome_state(&config);
    let zoom = zoom_seed(seed);
    let center = value.get("center").cloned().unwrap_or(Value::Null);
    stats.windows += 1;
    stats.seeds.push(seed);

    let mut index = 0;
    for &y in &ys {
        for x in min_x..=max_x {
            for z in min_z..=max_z {
                let cell = cells[index];
                index += 1;
                let slot = ALPHABET
                    .bytes()
                    .position(|byte| byte == cell)
                    .ok_or("cell character outside the alphabet")?;
                let mut official = *palette.get(slot).ok_or("cell index outside the palette")?;
                if corrupt_one && index == 1 {
                    official = if official == "minecraft:plains" {
                        "minecraft:desert"
                    } else {
                        "minecraft:plains"
                    };
                }
                let pos = BlockPos::new(x, y, z);
                let ours = name(biomes.biome(pos));
                stats.cells += 1;
                stats.biomes_seen.insert(official.to_owned());
                let (qx, qy, qz) = fiddled_corner(zoom, x, y, z);
                let corner_loaded = store.noise_biome(qx, qy, qz).is_some();
                if !corner_loaded {
                    stats.unloaded += 1;
                }
                if !(MIN_Y..=MAX_Y).contains(&y) {
                    stats.outside_height += 1;
                }
                // 只拿已加载的 quart 比：问群系源会推进没加载那条路的 R 树状态。
                // Only compare loaded quarts: asking the biome source would advance the
                // unloaded path's R-tree state.
                if store
                    .noise_biome(x >> 2, y >> 2, z >> 2)
                    .is_some_and(|own| name(own) != official)
                {
                    stats.interpolated_differs += 1;
                }
                if ours != official {
                    stats.mismatch_count += 1;
                    stats.mismatches.push(format!(
                        "seed {seed} window {center} ({x}, {y}, {z}) quart ({qx}, {qy}, {qz}) {}: \
                         official {official}, bamboo {ours}",
                        if corner_loaded { "loaded" } else { "unloaded" }
                    ));
                }
            }
        }
    }
    let generator = mc_bamboo_worldgen::Worldgen::shared()?.shared_generator(
        config.noise_settings_id().ok_or("missing noise settings")?,
        seed,
    )?;
    generator.reset_biome_state();
    let samples = value
        .get("regionSamples")
        .and_then(Value::as_array)
        .ok_or("missing region samples")?;
    if samples.len() != ys.len() * 6 * 6 || samples.is_empty() {
        return Err(format!("incomplete region samples for window {center}"));
    }
    for sample in samples {
        let [x, y, z, qx, qy, qz, id] = <[i32; 7]>::deserialize(sample)
            .map_err(|error| format!("invalid region sample: {error}"))?;
        let quart = generator.region_biome_quart(x, y, z);
        let region = generator.region_biome(x, y, z);
        stats.region_samples += 1;
        if quart != (qx, qy, qz) || region as i32 != id {
            stats.mismatch_count += 1;
            stats.mismatches.push(format!(
                "seed {seed} ({x}, {y}, {z}) world-generation lookup: official ({qx}, {qy}, {qz}) {}, bamboo {quart:?} {}",
                name(id as u32), name(region)
            ));
        }
    }
    Ok(())
}

fn name(id: u32) -> &'static str {
    biome::NAMES.get(id as usize).copied().unwrap_or("?")
}

fn int_list(value: &Value, key: &str) -> Result<Vec<i32>, String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("window line missing {key}"))?
        .iter()
        .map(|item| {
            item.as_i64()
                .and_then(|value| i32::try_from(value).ok())
                .ok_or_else(|| format!("{key} entry is not an i32"))
        })
        .collect()
}
