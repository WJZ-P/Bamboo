//! `light-pipeline`：整块生成期光照对拍。
//!
//! 官方在 JVM 里把中心 3×3 的每个区块按 `ChunkStatus` 顺序跑到 FEATURES，再用
//! 官方 `LevelLightEngine` 跑 `initializeLight` + `light`（`ChunkgenOracle.java
//! --light-pipeline`），输出 FEATURES 后 3×3 的方块状态 ID 和中心柱逐格天空光 /
//! 方块光。Bamboo 侧拿同一批方块 ID 走和 `gen-light` 一样的光引擎，同时调游戏
//! 流水线 `LIGHT` 阶段算一遍。官方输入测试光引擎；局部输入测试实际交付光照，
//! 并用旧完整输入区分裁剪导致的差异和已有的差异。
//!
//! `--break-carvers` 把游戏流水线的光照输入故意退回 CARVERS：树林、萤石、灯笼、
//! 结构光源附近必须报不一致，否则这批坐标没覆盖到会改光的地物。
//!
//! `--dimension nether|end`：Java 侧按 `DimensionType` 的高度和天空光开关跑官方光引擎；
//! Bamboo 侧调游戏里下界、末地宿主跑的同一份代码：完工合并规则合出的 3×3 FEATURES 方块
//! （`full_post_features_blocks`）逐格对官方，官方方块喂给按维度高度参数化的光引擎，游戏流水线
//! `LIGHT` 阶段（`generate_light_stage_with_input`，配置带维度）自己算的光也逐格对官方；
//! 下界和官方一样不建天空光引擎，天空光逐格读成 0。`--break-carvers` 同样适用。
//!
//! `light-pipeline`: whole-chunk generation-time light oracle. Vanilla runs the
//! center 3x3 through FEATURES and then through its official `LevelLightEngine`
//! (`initializeLight` + `light`), emitting the post-FEATURES block state ids and
//! the center column's per-cell sky/block light. Bamboo runs its engine on those
//! exact ids and also its own local `LIGHT` input. The old full view isolates
//! differences attributable to clipping outer writes. `--break-carvers` reverts the
//! pipeline input to CARVERS and must report mismatches near canopies, glowstone,
//! lanterns or structure light sources.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read},
    path::Path,
    process::{Command, Stdio},
};

use mc_bamboo_core::{BlockPos, ChunkPos, LightLayer};
use mc_bamboo_data::{registries, version};
use mc_bamboo_game::{
    region::RegionColumn,
    world_options::{LevelType, WorldGenConfig},
    worldgen::{GeneratedChunk, build_region_column},
    worldgen_light::{
        LightInput, full_post_features_blocks, generate_light_stage_with_input,
        post_features_blocks,
    },
};
use mc_bamboo_world::{
    MIN_Y, SECTION_COUNT, WORLD_HEIGHT,
    column::{ChunkColumn, ChunkColumnParts},
    light::generate::generate_light_from_layers,
};
use serde_json::Value;

use crate::oracle::collect_log;

const USAGE: &str = "usage: light-pipeline <java> [--seeds N] [--chunks N] [--salt S] \
     [--structures] [--dimension overworld|nether|end] [--target SEED X Z]... [--show N] \
     [--break-carvers]";
const DEFAULT_SHOW: usize = 8;
/// 一柱逐格数 `y × x × z`。 Cells per column.
const CELLS: usize = WORLD_HEIGHT as usize * 256;
/// 一个 quart 群系段的格子数。 Cells per biome section.
const BIOME_CELLS: usize = 64;

#[derive(Debug)]
struct Options {
    forwarded: Vec<String>,
    structures: bool,
    targets: Vec<(i64, i32, i32)>,
    show: usize,
    break_carvers: bool,
    /// `--dimension nether|end`；主世界为 `None`。
    dimension: Option<mc_bamboo_worldgen::dimension::Dimension>,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            forwarded: vec!["--light-pipeline".to_owned()],
            structures: false,
            targets: Vec::new(),
            show: DEFAULT_SHOW,
            break_carvers: false,
            dimension: None,
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--seeds" | "--chunks" | "--salt" => {
                    let value = args.next().ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend([arg.to_owned(), (*value).to_owned()]);
                }
                "--structures" => {
                    options.structures = true;
                    options.forwarded.push(arg.to_owned());
                }
                "--show" => {
                    options.show = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
                }
                "--target" => {
                    let number = |text: &str| -> Result<i64, String> {
                        text.parse().map_err(|_| USAGE.to_owned())
                    };
                    let seed = number(args.next().ok_or(USAGE)?)?;
                    let x = number(args.next().ok_or(USAGE)?)? as i32;
                    let z = number(args.next().ok_or(USAGE)?)? as i32;
                    options.targets.push((seed, x, z));
                }
                "--break-carvers" => options.break_carvers = true,
                "--dimension" => {
                    use mc_bamboo_worldgen::dimension::Dimension;
                    let dimension = Dimension::parse(args.next().ok_or(USAGE)?).ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend(["--dimension".to_owned(), dimension.name().to_owned()]);
                    options.dimension = (dimension != Dimension::Overworld).then_some(dimension);
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

#[derive(Debug, Default)]
struct Stats {
    scenes: u64,
    engine_cells: u64,
    pipeline_cells: u64,
    pipeline_light_diffs: u64,
    block_cells: u64,
    clipped_block_cells: u64,
    mismatches: Vec<String>,
}

/// 启动官方进程，一边读一边比较。`command` 已指向 `ChunkgenOracle.java`。
///
/// Launch the official process and compare each line. `command` already points
/// at `ChunkgenOracle.java`.
pub fn run(mut command: Command, queries_path: &Path, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    if options.dimension.is_some() && options.structures {
        return Err("--dimension nether|end does not support --structures yet".to_owned());
    }
    // 下界：荧石和岩浆多的区块；末地：黑曜石柱顶的火、出生平台、返回折跃门。
    // Nether: chunks rich in glowstone and lava; end: spike-top fire, the spawn
    // platform and a return gateway.
    let dimension_queries: &[(i64, i32, i32)] = match options.dimension {
        Some(mc_bamboo_worldgen::dimension::Dimension::Nether) => {
            &[(0, 0, 0), (1, 8, -13), (42, -3, 5), (2026, 100, 100)]
        }
        Some(_) => &[(0, 2, 0), (42, -3, -1), (0, 6, 0), (1, 89, 4)],
        None => &[],
    };
    // 默认查询：树林 / 发光地衣 / 矿石区；带结构组换成光源结构。
    // 有些结构（如沙漠神殿 (42,-375,-22)）的结构件写会撞上别的结构件，
    // 官方调度与 README 记录的「固定先后、先写的赢」本来就可能不同；
    // 那类坐标留给 `--target` 排查，默认表只放整块逐格一致的结构光源坐标。
    // Default queries cover canopies / glow lichen / ores; the structure group
    // uses light-bearing structure chunks. A few structure pieces overlap in a
    // way that depends on vanilla's scheduling (README documents Bamboo's fixed
    // first-writer order); those coordinates are left to `--target` diagnostics.
    let default_queries: &[(i64, i32, i32)] = if options.structures {
        &[(42, 17, 7), (42, -267, -276), (42, 4, 0)]
    } else {
        &[
            (2026, -2, -2),
            (2026, 0, 0),
            (2026, 2, 2),
            (42, 13, -400),
            (42, 255, -109),
            (0, 0, 0),
        ]
    };
    let targets = if !options.targets.is_empty() {
        options.targets.clone()
    } else if options.dimension.is_some() {
        dimension_queries.to_vec()
    } else if options.targets.is_empty() {
        default_queries.to_vec()
    } else {
        options.targets.clone()
    };
    let text = targets
        .iter()
        .map(|(seed, x, z)| format!("{seed} {x} {z}\n"))
        .collect::<String>();
    std::fs::write(queries_path, text)
        .map_err(|error| format!("cannot write {}: {error}", queries_path.display()))?;
    command.arg("--chunks-file").arg(queries_path);

    let mut child = command
        .args(&options.forwarded)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let mut report = Report {
        stats: Stats::default(),
        options: &options,
        header_ok: false,
        official_checks: 0,
        scene_keys: BTreeMap::new(),
    };
    let read = report.read_lines(BufReader::new(stdout));
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    read.map_err(|error| format!("{error}\n{log}"))?;
    if !status.success() {
        return Err(format!("ChunkgenOracle.java failed: {status}\n{log}"));
    }
    report.finish()
}

struct Report<'a> {
    stats: Stats,
    options: &'a Options,
    header_ok: bool,
    official_checks: u64,
    /// 每个场景里发光方块数，确认这批坐标真的覆盖到光源。
    scene_keys: BTreeMap<(i64, i32, i32), u64>,
}

impl Report<'_> {
    fn read_lines(&mut self, source: BufReader<impl Read>) -> Result<(), String> {
        for line in source.lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            let value: Value =
                serde_json::from_str(&line).map_err(|error| format!("bad oracle line: {error}"))?;
            match value.get("type").and_then(Value::as_str) {
                Some("header") => self.check_header(&value)?,
                Some("lightscene") => self.on_scene(&value)?,
                Some("end") => {
                    self.official_checks = value.get("checks").and_then(Value::as_u64).unwrap_or(0);
                }
                // `--light-pipeline` 仍会写 biomes 线，本对拍不用它。
                Some("biomes") => {}
                other => return Err(format!("unexpected oracle line {other:?}")),
            }
        }
        if !self.header_ok {
            return Err("oracle did not emit a header".to_owned());
        }
        Ok(())
    }

    fn check_header(&mut self, value: &Value) -> Result<(), String> {
        let get_str = |key: &str| -> Result<&str, String> {
            value
                .get(key)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("header missing {key}"))
        };
        let get_i64 = |key: &str| -> Result<i64, String> {
            value
                .get(key)
                .and_then(Value::as_i64)
                .ok_or_else(|| format!("header missing {key}"))
        };
        let reported = get_str("version")?;
        let protocol = get_i64("protocol")?;
        if reported != version::GAME_VERSION || protocol != i64::from(version::PROTOCOL_VERSION) {
            return Err(format!(
                "oracle is {reported}/{protocol}, bamboo is {}/{}",
                version::GAME_VERSION,
                version::PROTOCOL_VERSION
            ));
        }
        if let Some(dimension) = self.options.dimension {
            let settings = mc_bamboo_worldgen::Worldgen::shared()?
                .settings(dimension.noise_settings())
                .ok_or("missing noise settings")?;
            if get_i64("minY")? != i64::from(settings.min_y)
                || get_i64("height")? != i64::from(settings.height)
                || value.get("lightPipeline").and_then(Value::as_bool) != Some(true)
            {
                return Err("light-pipeline dimension or mode mismatch".to_owned());
            }
            crate::dimension_gen::check_level_height(
                dimension,
                value.get("levelMinY").and_then(Value::as_i64),
                value.get("levelHeight").and_then(Value::as_i64),
            )?;
            self.header_ok = true;
            return Ok(());
        }
        if get_i64("minY")? != i64::from(MIN_Y)
            || get_i64("height")? != i64::from(WORLD_HEIGHT)
            || value.get("lightPipeline").and_then(Value::as_bool) != Some(true)
        {
            return Err("light-pipeline dimension or mode mismatch".to_owned());
        }
        self.header_ok = true;
        Ok(())
    }

    /// 一条题：官方 3×3 方块 → 官方光；Bamboo 光引擎和游戏 LIGHT 阶段各算一遍。
    /// A scene: official 3x3 blocks → official light; compare Bamboo's engine and
    /// the game's LIGHT stage against it.
    fn on_scene(&mut self, value: &Value) -> Result<(), String> {
        let get = |key: &str| -> Result<i64, String> {
            value
                .get(key)
                .and_then(Value::as_i64)
                .ok_or_else(|| format!("lightscene line missing {key}"))
        };
        let (seed, x, z) = (get("seed")?, get("x")? as i32, get("z")? as i32);
        if value.get("structures").and_then(Value::as_bool) != Some(self.options.structures) {
            return Err(format!("seed {seed} ({x},{z}): structures flag mismatch"));
        }
        if let Some(dimension) = self.options.dimension {
            return self.on_dimension_scene(dimension, value, (seed, x, z));
        }
        if get("minY")? != i64::from(MIN_Y)
            || get("height")? != i64::from(WORLD_HEIGHT)
            || get("cells")? != CELLS as i64
        {
            return Err(format!("seed {seed} ({x},{z}): dimension mismatch"));
        }
        let palette = int_array(value, "palette")?;
        let chunks = value
            .get("chunks")
            .and_then(Value::as_array)
            .ok_or("lightscene line missing chunks")?;
        if chunks.len() != 9 {
            return Err(format!(
                "seed {seed} ({x},{z}): {} chunks vs 9",
                chunks.len()
            ));
        }
        let official_sky = byte_array(value, "sky")?;
        let official_block = byte_array(value, "block")?;
        if official_sky.len() != CELLS || official_block.len() != CELLS {
            return Err(format!("seed {seed} ({x},{z}): sky/block length mismatch"));
        }
        let mut built: Vec<(ChunkPos, GeneratedChunk)> = Vec::with_capacity(9);
        let mut center_region: Option<Box<RegionColumn>> = None;
        let mut emitters = 0_u64;
        for (grid, chunk) in chunks.iter().enumerate() {
            let dz = grid as i32 / 3 - 1;
            let dx = grid as i32 % 3 - 1;
            if chunk.get("dx").and_then(Value::as_i64) != Some(i64::from(dx))
                || chunk.get("dz").and_then(Value::as_i64) != Some(i64::from(dz))
            {
                return Err(format!("seed {seed} ({x},{z}) grid {grid}: dx/dz mismatch"));
            }
            let indices = int_array(chunk, "blocks")?;
            if indices.len() != CELLS {
                return Err(format!(
                    "seed {seed} ({x},{z}) grid {grid}: bad block count"
                ));
            }
            let generated = generated_chunk(&palette, &indices, &mut emitters)?;
            if dx == 0 && dz == 0 {
                center_region = Some(build_region_column(&generated).map_err(|error| {
                    format!("seed {seed} ({x},{z}): cannot assemble column: {error}")
                })?);
            }
            built.push((ChunkPos::new(x + dx, z + dz), generated));
        }
        let center_region =
            center_region.ok_or_else(|| format!("seed {seed} ({x},{z}): no center chunk"))?;
        self.scene_keys.insert((seed, x, z), emitters);

        // 0. 完整输入仍逐格对拍；另数实际 LIGHT 视图因裁剪改变的输入格。
        // 0. Compare the full input cell by cell; count input changes due to clipping separately.
        let config = WorldGenConfig {
            seed,
            level_type: LevelType::Normal,
            generate_structures: self.options.structures,
            ..WorldGenConfig::default()
        };
        let game_blocks = post_features_blocks(&config, x, z, None, &[])
            .map_err(|error| format!("seed {seed} ({x},{z}): post-features blocks: {error}"))?;
        let full_blocks = full_post_features_blocks(&config, x, z).map_err(|error| {
            format!("seed {seed} ({x},{z}): full post-features blocks: {error}")
        })?;
        if game_blocks[4] != full_blocks[4] {
            return Err(format!(
                "seed {seed} ({x},{z}): local lighting changed the center's block input"
            ));
        }
        self.stats.clipped_block_cells += full_blocks
            .iter()
            .flatten()
            .flatten()
            .zip(game_blocks.iter().flatten().flatten())
            .filter(|(full, local)| full != local)
            .count() as u64;
        for (grid, (official, game)) in built
            .iter()
            .map(|(_, generated)| generated.blocks.as_slice())
            .zip(full_blocks.iter())
            .enumerate()
        {
            let dz = grid as i32 / 3 - 1;
            let dx = grid as i32 % 3 - 1;
            for (y, (want, have)) in official.iter().zip(game.iter()).enumerate() {
                for (cell, (&want, &have)) in want.iter().zip(have.iter()).enumerate() {
                    self.stats.block_cells += 1;
                    if want == have || self.stats.mismatches.len() >= 20_000 {
                        continue;
                    }
                    let lx = cell / 16;
                    let lz = cell % 16;
                    self.stats.mismatches.push(format!(
                        "seed {seed} ({x},{z}) full blocks ({dx},{dz}) at ({lx},{},{lz}): official {want}, bamboo {have}",
                        y as i32 + MIN_Y
                    ));
                }
            }
        }

        // 1. 同一批方块喂给光引擎（和 gen-light 同样的路径）。
        let columns: Vec<(ChunkPos, &[Vec<u16>])> = built
            .iter()
            .map(|(pos, generated)| (*pos, generated.blocks.as_slice()))
            .collect();
        let light = generate_light_from_layers(ChunkPos::new(x, z), &columns)
            .map_err(|error| format!("seed {seed} ({x},{z}): engine: {error}"))?;
        let (engine_sky, engine_block) = light_cells(&center_region, &light)?;
        let base = Compare {
            pipeline: false,
            seed,
            x,
            z,
            layer: "",
            exact: None,
            min_y: MIN_Y,
        };
        compare_layer(
            &mut self.stats,
            Compare {
                layer: "engine sky",
                ..base
            },
            &official_sky,
            &engine_sky,
        );
        compare_layer(
            &mut self.stats,
            Compare {
                layer: "engine block",
                ..base
            },
            &official_block,
            &engine_block,
        );

        // 2. 游戏流水线 LIGHT 阶段自己挑的 3×3 方块算出来的光；改坏确认时
        //    故意把输入退回 CARVERS，比较器必须报不一致。
        let input = if self.options.break_carvers {
            LightInput::Carvers
        } else {
            LightInput::PostFeatures
        };
        let game = generate_light_stage_with_input(&config, x, z, None, &[], input)
            .map_err(|error| format!("seed {seed} ({x},{z}): pipeline: {error}"))?;
        let (game_sky, game_block) = light_cells(&center_region, &game)?;
        let exact = if !self.options.break_carvers
            && (game_sky != official_sky || game_block != official_block)
        {
            let full_columns: Vec<_> = built
                .iter()
                .map(|(pos, _)| *pos)
                .zip(full_blocks.iter().map(Vec::as_slice))
                .collect();
            let exact = generate_light_from_layers(ChunkPos::new(x, z), &full_columns)
                .map_err(|error| format!("seed {seed} ({x},{z}): full light: {error}"))?;
            Some(light_cells(&center_region, &exact)?)
        } else {
            None
        };
        let pipeline = Compare {
            pipeline: true,
            ..base
        };
        compare_layer(
            &mut self.stats,
            Compare {
                layer: "pipeline sky",
                exact: exact.as_ref().map(|(sky, _)| sky.as_slice()),
                ..pipeline
            },
            &official_sky,
            &game_sky,
        );
        compare_layer(
            &mut self.stats,
            Compare {
                layer: "pipeline block",
                exact: exact.as_ref().map(|(_, block)| block.as_slice()),
                ..pipeline
            },
            &official_block,
            &game_block,
        );
        self.stats.scenes += 1;
        Ok(())
    }

    /// `--dimension nether|end` 的一条题：官方 3×3 FEATURES 方块和中心柱光照，
    /// Bamboo 侧按同一口径合方块，再用按维度高度参数化的光引擎算光。
    ///
    /// One `--dimension nether|end` scene: the official 3×3 post-FEATURES blocks and
    /// centre-column light against Bamboo's merged blocks and the height-parameterised
    /// light engine.
    fn on_dimension_scene(
        &mut self,
        dimension: mc_bamboo_worldgen::dimension::Dimension,
        value: &Value,
        (seed, x, z): (i64, i32, i32),
    ) -> Result<(), String> {
        let kind = dimension.dimension_type();
        let cells = kind.height as usize * 256;
        let get = |key: &str| value.get(key).and_then(Value::as_i64);
        if get("minY") != Some(i64::from(kind.min_y))
            || get("height") != Some(i64::from(kind.height))
            || get("cells") != Some(cells as i64)
        {
            return Err(format!("seed {seed} ({x},{z}): dimension mismatch"));
        }
        let palette = int_array(value, "palette")?;
        let chunks = value
            .get("chunks")
            .and_then(Value::as_array)
            .ok_or("lightscene line missing chunks")?;
        if chunks.len() != 9 {
            return Err(format!(
                "seed {seed} ({x},{z}): {} chunks vs 9",
                chunks.len()
            ));
        }
        let official_sky = byte_array(value, "sky")?;
        let official_block = byte_array(value, "block")?;
        if official_sky.len() != cells || official_block.len() != cells {
            return Err(format!("seed {seed} ({x},{z}): sky/block length mismatch"));
        }
        let mut emitters = 0_u64;
        let mut official: Vec<Vec<Vec<u16>>> = Vec::with_capacity(9);
        for (grid, chunk) in chunks.iter().enumerate() {
            let dz = grid as i32 / 3 - 1;
            let dx = grid as i32 % 3 - 1;
            if chunk.get("dx").and_then(Value::as_i64) != Some(i64::from(dx))
                || chunk.get("dz").and_then(Value::as_i64) != Some(i64::from(dz))
            {
                return Err(format!("seed {seed} ({x},{z}) grid {grid}: dx/dz mismatch"));
            }
            let indices = int_array(chunk, "blocks")?;
            if indices.len() != cells {
                return Err(format!(
                    "seed {seed} ({x},{z}) grid {grid}: bad block count"
                ));
            }
            let mut layers = vec![vec![0_u16; 256]; kind.height as usize];
            for (cell, &id) in indices.iter().enumerate() {
                let state = *palette
                    .get(id as usize)
                    .ok_or_else(|| format!("palette index {id} out of range"))?;
                if mc_bamboo_data::light_emission(state) > 0 {
                    emitters += 1;
                }
                layers[cell / 256][cell % 256] = mc_bamboo_data::state_cell(state);
            }
            official.push(layers);
        }
        self.scene_keys.insert((seed, x, z), emitters);

        // 0. 游戏完工合并规则合出的 3×3 FEATURES 方块（配置带维度）逐格对官方。
        // 0. The game's merged 3x3 post-FEATURES blocks (dimension config) against
        //    the official ones.
        let config = WorldGenConfig {
            seed,
            level_type: LevelType::Normal,
            generate_structures: false,
            ..WorldGenConfig::default()
        }
        .for_dimension(match dimension {
            mc_bamboo_worldgen::dimension::Dimension::Overworld => mc_bamboo_core::DimId::Overworld,
            mc_bamboo_worldgen::dimension::Dimension::Nether => mc_bamboo_core::DimId::Nether,
            mc_bamboo_worldgen::dimension::Dimension::End => mc_bamboo_core::DimId::End,
        });
        let ours = full_post_features_blocks(&config, x, z)
            .map_err(|error| format!("seed {seed} ({x},{z}): post-features: {error}"))?;
        for (grid, (want, have)) in official.iter().zip(&ours).enumerate() {
            let dz = grid as i32 / 3 - 1;
            let dx = grid as i32 % 3 - 1;
            for (y, (want, have)) in want.iter().zip(have).enumerate() {
                for (cell, (&want, &have)) in want.iter().zip(have).enumerate() {
                    self.stats.block_cells += 1;
                    if want == have || self.stats.mismatches.len() >= 20_000 {
                        continue;
                    }
                    self.stats.mismatches.push(format!(
                        "seed {seed} ({x},{z}) {} blocks ({dx},{dz}) at ({},{},{}): official {want}, bamboo {have}",
                        dimension.name(),
                        cell / 16,
                        y as i32 + kind.min_y,
                        cell % 16
                    ));
                }
            }
        }

        // 1. 官方方块 → 按维度高度参数化的光引擎。
        // 1. Official blocks → the height-parameterised engine.
        let base = Compare {
            pipeline: false,
            seed,
            x,
            z,
            layer: "",
            exact: None,
            min_y: kind.min_y,
        };
        let (sky, block) = crate::dimension_gen::dimension_light(dimension, x, z, &official)?;
        compare_layer(
            &mut self.stats,
            Compare {
                layer: "engine sky",
                ..base
            },
            &official_sky,
            &sky,
        );
        compare_layer(
            &mut self.stats,
            Compare {
                layer: "engine block",
                ..base
            },
            &official_block,
            &block,
        );

        // 2. 游戏流水线 LIGHT 阶段自己挑的 3×3 方块算出来的光；改坏确认时故意把输入退回
        //    CARVERS。和官方不一样时再用完整合并的方块算一遍，分清是不是裁剪造成的。
        // 2. The game LIGHT stage on its own 3x3 input; the break check reverts
        //    the input to CARVERS. On a difference, recompute from the fully
        //    merged blocks to tell clipping apart.
        let input = if self.options.break_carvers {
            LightInput::Carvers
        } else {
            LightInput::PostFeatures
        };
        let game = generate_light_stage_with_input(&config, x, z, None, &[], input)
            .map_err(|error| format!("seed {seed} ({x},{z}): pipeline: {error}"))?;
        let height = mc_bamboo_world::LevelHeight::new(kind.min_y, kind.height);
        let (game_sky, game_block) =
            crate::dimension_gen::light_cells_in(height, kind.has_skylight, &game)
                .map_err(|error| format!("seed {seed} ({x},{z}): pipeline column: {error}"))?;
        let exact = if !self.options.break_carvers
            && (game_sky != official_sky || game_block != official_block)
        {
            Some(crate::dimension_gen::dimension_light(
                dimension, x, z, &ours,
            )?)
        } else {
            None
        };
        let pipeline = Compare {
            pipeline: true,
            ..base
        };
        compare_layer(
            &mut self.stats,
            Compare {
                layer: "pipeline sky",
                exact: exact.as_ref().map(|(sky, _)| sky.as_slice()),
                ..pipeline
            },
            &official_sky,
            &game_sky,
        );
        compare_layer(
            &mut self.stats,
            Compare {
                layer: "pipeline block",
                exact: exact.as_ref().map(|(_, block)| block.as_slice()),
                ..pipeline
            },
            &official_block,
            &game_block,
        );
        self.stats.scenes += 1;
        Ok(())
    }

    fn finish(self) -> Result<(), String> {
        let Stats {
            scenes,
            engine_cells,
            pipeline_cells,
            pipeline_light_diffs,
            block_cells,
            clipped_block_cells,
            mismatches,
        } = self.stats;
        println!(
            "light-pipeline: {scenes} scenes, {block_cells} full blocks, {clipped_block_cells} clipped input cells, {engine_cells} engine cells, \
             {pipeline_cells} pipeline cells ({pipeline_light_diffs} differing), {} mismatches, {} official checks, emitters {:?}",
            mismatches.len(),
            self.official_checks,
            self.scene_keys
        );
        if scenes == 0 {
            return Err("light-pipeline compared no scenes".to_owned());
        }
        if self.options.break_carvers {
            if mismatches.is_empty() {
                return Err(
                    "break-carvers reported 0 mismatches; the light input detector is broken"
                        .to_owned(),
                );
            }
            println!(
                "light-pipeline break confirmation: detector works ({} mismatches)",
                mismatches.len()
            );
            return Ok(());
        }
        // 这批坐标里至少要有一个发光方块，否则「0 不一致」可能只是没覆盖到光源。
        // At least one emitter must appear, or 0 mismatches could be a false green.
        if self.scene_keys.values().sum::<u64>() == 0 {
            return Err("light-pipeline queries contained no light-emitting blocks".to_owned());
        }
        if !mismatches.is_empty() {
            for message in mismatches.iter().take(self.options.show) {
                eprintln!("  MISMATCH {message}");
            }
            return Err(format!(
                "light-pipeline found {} mismatches",
                mismatches.len()
            ));
        }
        println!("light-pipeline: 0 mismatches");
        Ok(())
    }
}

/// 把官方的 palette + 下标还原成一份 `GeneratedChunk`，顺便数发光方块。
/// Rebuild a `GeneratedChunk` from the official palette + indices and count emitters.
fn generated_chunk(
    palette: &[u32],
    indices: &[u32],
    emitters: &mut u64,
) -> Result<GeneratedChunk, String> {
    let mut blocks = Vec::with_capacity(WORLD_HEIGHT as usize);
    for y in 0..WORLD_HEIGHT as usize {
        let mut layer = Vec::with_capacity(256);
        for column in 0..256 {
            let id = indices[y * 256 + column] as usize;
            let state = *palette
                .get(id)
                .ok_or_else(|| format!("palette index {id} out of range"))?;
            if mc_bamboo_data::light_emission(state) > 0 {
                *emitters += 1;
            }
            layer.push(mc_bamboo_data::state_cell(state));
        }
        blocks.push(layer);
    }
    let biomes = vec![vec![registries::biome::PLAINS as u32; BIOME_CELLS]; SECTION_COUNT];
    Ok(GeneratedChunk {
        blocks,
        biomes,
        heightmaps: Default::default(),
        post_processing: Vec::new(),
        block_entities: Vec::new(),
        entities: Vec::new(),
        dimension: mc_bamboo_core::DimId::Overworld,
        entity_tags: Vec::new(),
        ticks: Vec::new(),
    })
}

/// 把 `GeneratedLight` 装进真正的 `ChunkColumn`（走官方 `None` 段天空光回退）。
/// Install `GeneratedLight` into a real `ChunkColumn` (vanilla's `None`-section
/// sky fallback) and read per-cell sky/block light.
fn light_cells(
    center: &RegionColumn,
    light: &mc_bamboo_world::light::generate::GeneratedLight,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut parts = ChunkColumnParts::read_from(center.parts().column);
    parts.light = [light.sky.clone(), light.block.clone()];
    parts.light_on = true;
    let column = ChunkColumn::from_parts(parts)
        .map_err(|error| format!("cannot install generated light: {error}"))?;
    let mut sky = Vec::with_capacity(CELLS);
    let mut block = Vec::with_capacity(CELLS);
    for y in MIN_Y..MIN_Y + WORLD_HEIGHT {
        for x in 0..16 {
            for z in 0..16 {
                let at = BlockPos::new(x, y, z);
                sky.push(column.light_value(LightLayer::Sky, at));
                block.push(column.light_value(LightLayer::Block, at));
            }
        }
    }
    Ok((sky, block))
}

/// 一条逐格比较的上下文：场景坐标、层名、是不是流水线那一组。
/// Context for one cell-by-cell comparison: scene coordinates, layer, group.
#[derive(Debug, Clone, Copy)]
struct Compare<'a> {
    pipeline: bool,
    seed: i64,
    x: i32,
    z: i32,
    layer: &'a str,
    exact: Option<&'a [u8]>,
    /// 区块最低格，报错文案里的 y 用它。 The chunk's lowest block, for messages.
    min_y: i32,
}

/// 逐格比较一层光。 Compare one light layer cell by cell.
fn compare_layer(stats: &mut Stats, at: Compare<'_>, official: &[u8], bamboo: &[u8]) {
    for (cell, (&expected, &ours)) in official.iter().zip(bamboo).enumerate() {
        if at.pipeline {
            stats.pipeline_cells += 1;
        } else {
            stats.engine_cells += 1;
        }
        if expected == ours {
            continue;
        }
        if at.pipeline {
            stats.pipeline_light_diffs += 1;
        }
        let y = cell as i32 / 256 + at.min_y;
        let lx = (cell % 256) / 16;
        let lz = cell % 16;
        let detail = || {
            format!(
                "seed {} ({},{}) {} at ({},{y},{}): official {expected}, bamboo {ours}",
                at.seed,
                at.x,
                at.z,
                at.layer,
                at.x * 16 + lx as i32,
                at.z * 16 + lz as i32
            )
        };
        if let Some(exact) = at.exact {
            let full = exact[cell];
            let cause = if full == expected {
                "outer feature writes (source or occlusion)"
            } else if full == ours {
                "already present with the full input"
            } else {
                "full-input mismatch also altered by clipping"
            };
            eprintln!("  LIGHT DIFF {}, full {full}: {cause}", detail());
        }
        if stats.mismatches.len() < 20_000 {
            stats.mismatches.push(detail());
        }
    }
}

fn int_array(value: &Value, key: &str) -> Result<Vec<u32>, String> {
    let array = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("line missing {key} array"))?;
    array
        .iter()
        .map(|entry| {
            entry
                .as_u64()
                .map(|v| v as u32)
                .ok_or_else(|| format!("{key} entry is not a number"))
        })
        .collect()
}

fn byte_array(value: &Value, key: &str) -> Result<Vec<u8>, String> {
    let array = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| format!("line missing {key} array"))?;
    array
        .iter()
        .map(|entry| {
            entry
                .as_u64()
                .map(|v| v as u8)
                .ok_or_else(|| format!("{key} entry is not a number"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_forward_scene_args_and_break_confirmation() {
        let options = Options::parse(&[
            "--seeds",
            "2",
            "--chunks",
            "3",
            "--structures",
            "--break-carvers",
        ])
        .unwrap();
        assert!(options.forwarded.contains(&"--light-pipeline".to_owned()));
        assert!(options.forwarded.contains(&"--structures".to_owned()));
        assert!(options.structures);
        assert!(options.break_carvers);
        assert!(Options::parse(&["--bogus"]).is_err());
    }

    /// 故意改坏一格：逐格比较必须报不一致。
    /// Deliberately break one cell: the comparator must report a mismatch.
    #[test]
    fn layer_comparator_detects_a_single_wrong_cell() {
        let official = vec![0u8; 4];
        let mut stats = Stats::default();
        compare_layer(
            &mut stats,
            Compare {
                pipeline: false,
                seed: 1,
                x: 0,
                z: 0,
                layer: "sky",
                exact: None,
                min_y: MIN_Y,
            },
            &official,
            &official,
        );
        assert!(stats.mismatches.is_empty());
        assert_eq!(stats.engine_cells, 4);

        let broken = vec![0u8, 1, 0, 0];
        let mut stats = Stats::default();
        compare_layer(
            &mut stats,
            Compare {
                pipeline: true,
                seed: 1,
                x: 0,
                z: 0,
                layer: "sky",
                exact: None,
                min_y: MIN_Y,
            },
            &official,
            &broken,
        );
        assert_eq!(stats.mismatches.len(), 1);
        assert_eq!(stats.pipeline_cells, 4);
        assert_eq!(stats.pipeline_light_diffs, 1);
    }
}
