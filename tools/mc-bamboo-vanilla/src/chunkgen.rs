//! 区块级对拍：官方在 JVM 里生成到 `BIOMES` 和 `NOISE`，Bamboo 用 `mc-bamboo-worldgen`
//! 重算同一个区块，逐 quart 格、逐方块比较。
//!
//! `ChunkgenOracle.java` 不启动服务端：它按官方的加载流程读数据包注册表，造一个
//! `ProtoChunk`，调 `ChunkGenerator.createBiomes` 和（反射）`NoiseBasedChunkGenerator.doFill`。
//! 26.3 的 `terrain` 状态把噪声、地表规则、雕刻器合在一步里，所以 NOISE 阶段就是
//! `doFill` 跑完那一刻，不是 `ChunkStatus` 的一个独立状态。
//!
//! 官方的方块按名字给（`BlockState.toString()`），Bamboo 存的是默认状态 ID，
//! `mc-bamboo-data` 里查回名字再比；这一步只有石头、空气、水、岩浆几个默认状态。

use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_data::{block_by_name, registries, version};
use mc_bamboo_worldgen::{
    Worldgen,
    chunk::{Generator, Stage},
    dimension::Dimension,
    feature::state::state_from_official_name,
    feature::{FeatureChunks, Heightmaps, world::prime_heightmaps},
};
use serde::Deserialize;

use crate::oracle::collect_log;

const USAGE: &str = "usage: chunkgen <java> [--seeds N] [--chunks N] [--salt S] \
     [--dimension overworld|nether|end] [--chunks-file PATH] \
     [--through STAGE] [--steps 6] [--types ID,ID | --feature-types IDS] [--ore-only] [--show N] \
     [--chunk X Z] [--scan N] [--break-self-test] \
     (--chunk X Z + --scan N = contiguous grid centered on X,Z)";
/// 完整的 11 个地物步骤；`--steps` 只是过渡期的诊断开关。
const ALL_STEPS: i32 = (1 << 11) - 1;
const DEFAULT_SHOW: usize = 8;

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Line {
    Header {
        version: String,
        protocol: i32,
        settings: String,
        preset: String,
        #[serde(rename = "minY")]
        min_y: i32,
        height: i32,
        #[serde(rename = "seaLevel")]
        sea_level: i32,
        through: Option<i32>,
        /// `--dimension` 时官方 `DimensionType` 的区块高度；没给时区块和噪声设置一样高。
        /// The official `DimensionType` chunk height under `--dimension`; absent, the
        /// chunk is as tall as the noise settings.
        dimension: Option<String>,
        #[serde(rename = "levelMinY")]
        level_min_y: Option<i32>,
        #[serde(rename = "levelHeight")]
        level_height: Option<i32>,
    },
    /// 一个区块的群系：24 段，每段 64 个 quart 格，顺序 x、y、z。
    Biomes {
        seed: i64,
        x: i32,
        z: i32,
        sections: Vec<Vec<String>>,
    },
    /// 一个区块某个阶段的方块：调色板加 16×高度×16 的下标，顺序 y、x、z。
    Noise {
        seed: i64,
        x: i32,
        z: i32,
        palette: Vec<String>,
        blocks: Vec<u16>,
    },
    Surface {
        seed: i64,
        x: i32,
        z: i32,
        palette: Vec<String>,
        blocks: Vec<u16>,
    },
    Carvers {
        seed: i64,
        x: i32,
        z: i32,
        palette: Vec<String>,
        blocks: Vec<u16>,
    },
    /// `features` 阶段：中心加 8 个邻居，各带自己的调色板。
    Features {
        seed: i64,
        x: i32,
        z: i32,
        chunks: Vec<FeatureChunkLine>,
        steps: i32,
    },
    End {
        checks: u64,
    },
}

#[derive(Debug, Deserialize)]
struct FeatureChunkLine {
    dx: i32,
    dz: i32,
    palette: Vec<String>,
    blocks: Vec<u16>,
}

#[derive(Debug)]
struct Options {
    forwarded: Vec<String>,
    show: Option<usize>,
    /// 只比 BIOMES，跳过方块阶段。
    biomes_only: bool,
    /// `--through` 是否显式指定过（没指定时兼容旧版 oracle 的 header）。
    through_set: bool,
    /// 转发给 Java 侧的最终阶段。
    through: Stage,
    /// 是否要跑到 `features`（`Stage` 只到 carvers，features 是另一个入口）。
    features: bool,
    /// 转发给 Java 侧的 `--steps` 掩码。
    steps: i32,
    /// `--types` / `--feature-types` / `--ore-only`：条目是 Feature 类型 ID 或 placed
    /// feature 注册名；Java 侧只留这些 placed feature，Rust 侧用同一组条目过滤 indices。
    /// `None` 表示不过滤（跑全部）。`--types` 是 `--feature-types` 的兼容别名。
    ///
    /// `--types` / `--feature-types` / `--ore-only`: each entry is a Feature type ID
    /// or a placed-feature registry name; Java keeps only those placed features and
    /// Rust filters indices by the same set. `None` means no filtering. `--types` is
    /// a compatibility alias for `--feature-types`.
    feature_types: Option<Vec<String>>,
    /// 自检：故意改坏一个方块，确认比较器会报不一致。
    /// Self-test: deliberately break one block so the comparator must report a mismatch.
    break_self_test: bool,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            forwarded: Vec::new(),
            show: None,
            biomes_only: false,
            through_set: false,
            through: Stage::Noise,
            features: false,
            steps: ALL_STEPS,
            feature_types: None,
            break_self_test: false,
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--seeds" | "--chunks" | "--salt" | "--steps" | "--types" | "--feature-types" => {
                    let value = args.next().ok_or(USAGE)?;
                    if arg == "--steps" {
                        let mut mask = 0_i32;
                        for part in value.split(',') {
                            let step: i32 = part.trim().parse().map_err(|_| USAGE)?;
                            if !(0..11).contains(&step) {
                                return Err(USAGE.to_owned());
                            }
                            mask |= 1 << step;
                        }
                        options.steps = mask;
                    } else if arg == "--types" || arg == "--feature-types" {
                        let selectors: Vec<String> = value
                            .split(',')
                            .map(|s| s.trim().to_owned())
                            .filter(|s| !s.is_empty())
                            .collect();
                        options.feature_types = Some(selectors);
                    }
                    // Java 侧只认 `--feature-types`；`--types` 是兼容别名，转发时改名。
                    // Java only knows `--feature-types`; `--types` is an alias renamed here.
                    let forwarded_arg = if arg == "--types" {
                        "--feature-types".to_owned()
                    } else {
                        arg.to_owned()
                    };
                    options
                        .forwarded
                        .extend([forwarded_arg, (*value).to_owned()]);
                }
                "--ore-only" => {
                    options.feature_types = Some(vec!["minecraft:ore".to_owned()]);
                    options.forwarded.push("--ore-only".to_owned());
                }
                "--biomes-only" => {
                    options.biomes_only = true;
                    options.through_set = true;
                    options
                        .forwarded
                        .extend(["--through".to_owned(), "biomes".to_owned()]);
                }
                "--through" => {
                    options.through_set = true;
                    let value = args.next().ok_or(USAGE)?;
                    options.through = match *value {
                        "biomes" => {
                            options.biomes_only = true;
                            Stage::Noise
                        }
                        "noise" => Stage::Noise,
                        "surface" => Stage::Surface,
                        "carvers" => Stage::Carvers,
                        "features" => {
                            options.features = true;
                            Stage::Carvers
                        }
                        _ => return Err(USAGE.to_owned()),
                    };
                    options
                        .forwarded
                        .extend(["--through".to_owned(), (*value).to_owned()]);
                }
                "--show" => {
                    let value = args.next().ok_or(USAGE)?;
                    options.show = Some(value.parse().map_err(|_| USAGE)?);
                }
                // `--dimension` 同样只转发：Java 侧在 header 里报维度和区块高度。
                // `--dimension` is forwarded too; Java reports the dimension and the chunk
                // height in the header.
                "--dimension" => {
                    let value = args.next().ok_or(USAGE)?;
                    if Dimension::parse(value).is_none() {
                        return Err(USAGE.to_owned());
                    }
                    options
                        .forwarded
                        .extend(["--dimension".to_owned(), (*value).to_owned()]);
                }
                // `--settings` 只转发给 Java 侧；Rust 侧靠 header 里的 settings / preset
                // 反查自己的 `Settings`，不需要提前知道。
                // `--settings` is forwarded only; Rust looks its own `Settings` up from the
                // settings / preset fields in the header.
                "--settings" => {
                    let value = args.next().ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend(["--settings".to_owned(), (*value).to_owned()]);
                }
                // 精确复现单个区块 / 大范围地形扫描 / 以该区块为中心的连续网格，
                // 都只转发给 Java 侧来出坐标，组合语义也在 Java 侧解释。
                // Exact single-chunk reproduction / wide terrain scan / contiguous grid
                // centered on that chunk: all are forwarded to the Java side, which produces
                // the coordinates and interprets the combined form.
                "--chunk" => {
                    let x = args.next().ok_or(USAGE)?;
                    let z = args.next().ok_or(USAGE)?;
                    options.forwarded.extend([
                        "--chunk".to_owned(),
                        (*x).to_owned(),
                        (*z).to_owned(),
                    ]);
                }
                "--scan" => {
                    let value = args.next().ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend(["--scan".to_owned(), (*value).to_owned()]);
                }
                // `--chunks-file`：每行「种子 x z」，Java 侧按文件出题（定点复现稀有地物）。
                // `--chunks-file`: one "seed x z" per line, read by the Java side (pins
                // chunks with rare features).
                "--chunks-file" => {
                    let value = args.next().ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend(["--chunks-file".to_owned(), (*value).to_owned()]);
                }
                "--break-self-test" => options.break_self_test = true,
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

#[derive(Debug)]
struct Report<'a> {
    worldgen: &'a Worldgen,
    generators: HashMap<i64, Generator>,
    /// header 里的 `settings`：`Generator::with_settings` 用它选 `NoiseGeneratorSettings`。
    ///
    /// The `settings` from the header, used by `Generator::with_settings`.
    settings: String,
    /// header 里的 `preset`：`minecraft:overworld` 或 `minecraft:nether`。
    ///
    /// The `preset` from the header: `minecraft:overworld` or `minecraft:nether`.
    preset: String,
    /// header 里的 `minY` / `height`：features 的 9 宫格和高度图要按维度取。
    ///
    /// `minY` / `height` from the header; the feature 3x3 grid and heightmaps follow the
    /// dimension.
    min_y: i32,
    height: i32,
    /// header 里的维度；`Some` 时生成器照 `LevelStem` 建（[`Generator::for_dimension`]），
    /// `min_y` / `height` 是区块（`DimensionType`）的高度。
    ///
    /// The header's dimension; when `Some` the generator follows the `LevelStem`
    /// ([`Generator::for_dimension`]) and `min_y` / `height` are the chunk
    /// (`DimensionType`) height.
    dimension: Option<Dimension>,
    /// 按维度对拍时，每个区块出现过的群系（按区块计数），报告覆盖面用。
    /// Per-dimension runs: how many chunks contained each biome, for coverage.
    biome_chunks: std::collections::BTreeMap<String, u64>,
    biomes: u64,
    blocks: Vec<u64>,
    features_blocks: u64,
    features_chunks: u64,
    skipped_chunks: u64,
    chunks: u64,
    checks: u64,
    through: Stage,
    through_set: bool,
    biomes_only: bool,
    features: bool,
    steps: i32,
    feature_types: Option<Vec<String>>,
    mismatches: Vec<String>,
    show: usize,
    ended: bool,
    break_self_test: bool,
}

/// 启动官方进程，一边读一边比较。`command` 已经是能运行 `ChunkgenOracle.java` 的命令。
pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    let worldgen = Worldgen::load()?;
    let mut child = command
        .args(&options.forwarded)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;

    let mut report = Report {
        worldgen: &worldgen,
        generators: HashMap::new(),
        settings: "minecraft:overworld".to_owned(),
        preset: "minecraft:overworld".to_owned(),
        min_y: -64,
        height: 384,
        dimension: None,
        biome_chunks: std::collections::BTreeMap::new(),
        biomes: 0,
        blocks: vec![0; Stage::Carvers as usize + 1],
        features_blocks: 0,
        features_chunks: 0,
        skipped_chunks: 0,
        chunks: 0,
        checks: 0,
        through: options.through,
        through_set: options.through_set,
        biomes_only: options.biomes_only,
        features: options.features,
        steps: options.steps,
        feature_types: options.feature_types,
        mismatches: Vec::new(),
        show: options.show.unwrap_or(DEFAULT_SHOW),
        ended: false,
        break_self_test: options.break_self_test,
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

impl Report<'_> {
    fn read_lines(&mut self, source: BufReader<impl Read>) -> Result<(), String> {
        for line in source.lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            let parsed: Line = serde_json::from_str(&line)
                .map_err(|error| format!("bad chunkgen oracle line: {error}"))?;
            match parsed {
                Line::Header {
                    version: reported,
                    protocol,
                    settings,
                    preset,
                    min_y,
                    height,
                    sea_level,
                    through,
                    dimension,
                    level_min_y,
                    level_height,
                } => {
                    if self.through_set
                        && let Some(reported) = through
                    {
                        let expected = if self.biomes_only {
                            0
                        } else if self.features {
                            4
                        } else {
                            match self.through {
                                Stage::Noise => 1,
                                Stage::Surface => 2,
                                Stage::Carvers => 3,
                            }
                        };
                        if reported != expected {
                            return Err(format!(
                                "oracle ran through stage {reported}, bamboo compares {expected}"
                            ));
                        }
                    }
                    if reported != version::GAME_VERSION || protocol != version::PROTOCOL_VERSION {
                        return Err(format!(
                            "oracle is {reported}/{protocol}, bamboo is {}/{}",
                            version::GAME_VERSION,
                            version::PROTOCOL_VERSION
                        ));
                    }
                    // 只接受导出的两个群系预设；`minecraft:nether` 用下界的
                    // multi_noise 预设，其余主世界变体共用 overworld。
                    // Only the two exported biome presets are accepted; `minecraft:nether`
                    // uses the nether multi_noise preset, the overworld variants share
                    // overworld.
                    if preset != "minecraft:overworld"
                        && preset != "minecraft:nether"
                        && preset != "minecraft:the_end"
                    {
                        return Err(format!("unexpected preset {preset}"));
                    }
                    let ours = self
                        .worldgen
                        .settings(&settings)
                        .ok_or_else(|| format!("missing settings {settings}"))?;
                    if ours.min_y != min_y || ours.height != height || ours.sea_level != sea_level {
                        return Err(format!(
                            "settings differ: official {min_y}/{height}/{sea_level}, bamboo {}/{}/{}",
                            ours.min_y, ours.height, ours.sea_level
                        ));
                    }
                    // 后续区块的 `Generator` 要跟着 header 走，不能写死主世界。
                    // Later chunks build their `Generator` from the header, not from a
                    // hardcoded overworld.
                    self.settings = settings.clone();
                    self.preset = preset.clone();
                    self.min_y = min_y;
                    self.height = height;
                    if let Some(name) = dimension {
                        let dimension = Dimension::parse(&name)
                            .ok_or_else(|| format!("unknown dimension {name}"))?;
                        if dimension.noise_settings() != settings {
                            return Err(format!(
                                "dimension {name} uses {settings}, bamboo expects {}",
                                dimension.noise_settings()
                            ));
                        }
                        let kind = dimension.dimension_type();
                        let official = (level_min_y, level_height);
                        if official != (Some(kind.min_y), Some(kind.height)) {
                            return Err(format!(
                                "dimension {name} chunk height: official {official:?}, bamboo {}+{}",
                                kind.min_y, kind.height
                            ));
                        }
                        self.dimension = Some(dimension);
                        self.min_y = kind.min_y;
                        self.height = kind.height;
                    }
                }
                Line::Biomes {
                    seed,
                    x,
                    z,
                    sections,
                } => self.compare_biomes(seed, x, z, &sections),
                Line::Noise {
                    seed,
                    x,
                    z,
                    palette,
                    blocks,
                } => self.compare_blocks(Stage::Noise, seed, x, z, &palette, &blocks),
                Line::Surface {
                    seed,
                    x,
                    z,
                    palette,
                    blocks,
                } => self.compare_blocks(Stage::Surface, seed, x, z, &palette, &blocks),
                Line::Carvers {
                    seed,
                    x,
                    z,
                    palette,
                    blocks,
                } => self.compare_blocks(Stage::Carvers, seed, x, z, &palette, &blocks),
                Line::Features {
                    seed,
                    x,
                    z,
                    chunks,
                    steps,
                } => self.compare_features(seed, x, z, &chunks, steps),
                Line::End { checks } => {
                    self.checks = checks;
                    self.ended = true;
                }
            }
        }
        Ok(())
    }

    fn generator(&mut self, seed: i64) -> Result<&Generator, String> {
        if !self.generators.contains_key(&seed) {
            let generator = match self.dimension {
                Some(dimension) => Generator::for_dimension(self.worldgen, dimension, seed)?,
                None => {
                    Generator::with_settings(self.worldgen, &self.settings, &self.preset, seed)?
                }
            };
            self.generators.insert(seed, generator);
        }
        Ok(self.generators.get(&seed).expect("刚插进去"))
    }

    fn compare_biomes(&mut self, seed: i64, x: i32, z: i32, sections: &[Vec<String>]) {
        if self.dimension.is_some() {
            let mut seen: Vec<&String> = sections.iter().flatten().collect();
            seen.sort_unstable();
            seen.dedup();
            for name in seen {
                *self.biome_chunks.entry(name.clone()).or_default() += 1;
            }
        }
        let ours = match self
            .generator(seed)
            .and_then(|generator| generator.biomes(x, z))
        {
            Ok(sections) => sections,
            Err(error) => {
                self.mismatch(format!("biomes seed {seed} chunk ({x},{z}): {error}"));
                return;
            }
        };
        if ours.len() != sections.len() {
            self.mismatch(format!(
                "biomes seed {seed} chunk ({x},{z}): {} sections vs official {}",
                ours.len(),
                sections.len()
            ));
            return;
        }
        for (section, (actual, expected)) in ours.iter().zip(sections).enumerate() {
            if actual.len() != expected.len() {
                self.mismatch(format!(
                    "biomes seed {seed} chunk ({x},{z}) section {section}: {} cells vs {}",
                    actual.len(),
                    expected.len()
                ));
                return;
            }
            for (cell, (id, name)) in actual.iter().zip(expected).enumerate() {
                let ours = registries::biome::NAMES
                    .get(*id as usize)
                    .copied()
                    .unwrap_or("<unknown>");
                self.biomes += 1;
                if ours != name {
                    self.mismatch(format!(
                        "biomes seed {seed} chunk ({x},{z}) section {section} cell {cell}: official {name}, bamboo {ours}"
                    ));
                }
            }
        }
    }

    fn compare_blocks(
        &mut self,
        stage: Stage,
        seed: i64,
        x: i32,
        z: i32,
        palette: &[String],
        expected: &[u16],
    ) {
        let label = match stage {
            Stage::Noise => "noise",
            Stage::Surface => "surface",
            Stage::Carvers => "carvers",
        };
        if stage == Stage::Noise {
            self.chunks += 1;
        }
        // 官方的调色板是 `BlockState.toString()`，目前只有四个默认状态。
        let state_of = |name: &str| -> Option<u32> {
            // `Block{minecraft:stone}` 或 `Block{minecraft:water}[level=0]`。
            // terrain 三步都只放默认状态，属性全是默认值，忽略属性即可。
            let body = name.strip_prefix("Block{")?;
            let (id, _) = body.split_once('}')?;
            Some(block_by_name(id)?.default_state)
        };
        let mut states = Vec::with_capacity(palette.len());
        for name in palette {
            match state_of(name) {
                Some(state) => states.push(state),
                None => {
                    self.mismatch(format!(
                        "{label} seed {seed} chunk ({x},{z}): unknown state {name}"
                    ));
                    return;
                }
            }
        }
        let mut ours = match self
            .generator(seed)
            .and_then(|generator| generator.terrain(x, z, stage))
        {
            Ok(layers) => layers,
            Err(error) => {
                self.mismatch(format!("{label} seed {seed} chunk ({x},{z}): {error}"));
                return;
            }
        };
        // 自检：在第一个 NOISE 区块改坏一格，确认逐方块比较器确实会报不一致。
        // Self-test: break one block in the first NOISE chunk so the block-by-block
        // comparator must report a mismatch.
        if self.break_self_test && stage == Stage::Noise && self.chunks == 1 {
            ours[0][0] = u16::MAX;
        }
        let height = ours.len();
        if expected.len() != height * 256 {
            self.mismatch(format!(
                "{label} seed {seed} chunk ({x},{z}): {} blocks vs official {}",
                height * 256,
                expected.len()
            ));
            return;
        }
        for (index, (official_index, layer)) in
            expected.iter().zip(ours.iter().flatten()).enumerate()
        {
            let id = usize::from(*official_index);
            if id >= states.len() {
                self.mismatch(format!(
                    "{label} seed {seed} chunk ({x},{z}) at {index}: official palette index {id} out of range"
                ));
                return;
            }
            let official = states[id];
            let bamboo = u32::from(*layer);
            self.blocks[stage as usize] += 1;
            if official != bamboo {
                // y 只是报错文案用的，必须跟着维度的 min_y 走，不能写死主世界的 -64。
                // The y is only for the message and must follow the dimension's min_y
                // instead of the hardcoded overworld -64.
                self.mismatch(format!(
                    "{label} seed {seed} chunk ({x},{z}) y {} x {} z {}: official {} ({}), bamboo {}",
                    index as i32 / 256 + self.min_y,
                    (index % 256) / 16,
                    index % 16,
                    palette[id],
                    official,
                    bamboo
                ));
            }
        }
    }

    /// `features` 阶段：Java 侧跑完 11（或 `--steps` 指定的）步之后输出 9 宫格，
    /// Bamboo 用同样 9 个 CARVERS 区块跑 `Generator::features()` 再逐方块比较。
    fn compare_features(
        &mut self,
        seed: i64,
        x: i32,
        z: i32,
        chunks: &[FeatureChunkLine],
        steps: i32,
    ) {
        if steps != self.steps {
            self.mismatch(format!(
                "features seed {seed} chunk ({x},{z}): oracle steps {steps}, bamboo {}",
                self.steps
            ));
            return;
        }
        if chunks.len() != 9 {
            self.mismatch(format!(
                "features seed {seed} chunk ({x},{z}): {} chunks vs 9",
                chunks.len()
            ));
            return;
        }
        self.chunks += 1;

        // 先核对形状和调色板，并算出 9 个区块的期望方块。
        let mut expected: Vec<Vec<u32>> = Vec::with_capacity(9);
        for (index, chunk) in chunks.iter().enumerate() {
            let dz = index as i32 / 3 - 1;
            let dx = index as i32 % 3 - 1;
            if chunk.dx != dx || chunk.dz != dz {
                self.mismatch(format!(
                    "features seed {seed} chunk ({x},{z}) index {index}: ({},{}) vs ({dx},{dz})",
                    chunk.dx, chunk.dz
                ));
                return;
            }
            if chunk.blocks.len() != self.height as usize * 256 {
                self.mismatch(format!(
                    "features seed {seed} chunk ({x},{z}) ({dx},{dz}): {} blocks vs {}",
                    chunk.blocks.len(),
                    self.height as usize * 256
                ));
                return;
            }
            let mut palette = Vec::with_capacity(chunk.palette.len());
            for name in &chunk.palette {
                match state_from_official_name(name) {
                    Ok(state) => palette.push(state),
                    Err(error) => {
                        self.mismatch(format!(
                            "features seed {seed} chunk ({x},{z}) ({dx},{dz}): {error}"
                        ));
                        return;
                    }
                }
            }
            let mut states = Vec::with_capacity(chunk.blocks.len());
            for &id in &chunk.blocks {
                let Some(&state) = palette.get(id as usize) else {
                    self.mismatch(format!(
                        "features seed {seed} chunk ({x},{z}) ({dx},{dz}): palette index {id} out of range"
                    ));
                    return;
                };
                states.push(state);
            }
            expected.push(states);
        }

        // 造 9 个区块的 CARVERS 结果 + BIOMES 群系格 + primed 高度图。
        // 先把过滤清单拷出来，避免和 `self.generator` 的可变借用冲突。
        // Copy the filter out first to avoid clashing with the `self.generator` borrow.
        let allowed = self.feature_types.clone();
        let min_y = self.min_y;
        let height = self.height;
        let generator = match self.generator(seed) {
            Ok(generator) => generator,
            Err(error) => {
                self.mismatch(format!("features seed {seed} chunk ({x},{z}): {error}"));
                return;
            }
        };
        let mut blocks: Vec<Vec<Vec<u16>>> = Vec::with_capacity(9);
        let mut biomes: Vec<Vec<Vec<u32>>> = Vec::with_capacity(9);
        let mut heights: Vec<Heightmaps> = Vec::with_capacity(9);
        for dz in -1..=1 {
            for dx in -1..=1 {
                let cx = x + dx;
                let cz = z + dz;
                // 和游戏、和官方地物对拍一样走真实服务端路径：地表读 3×3 区块里存的群系格。
                // Same real-server path as the game and the Java features oracle: the
                // surface reads the biome cells stored in the 3x3 chunk region.
                let region = match generator.biome_region(cx, cz) {
                    Ok(region) => region,
                    Err(error) => {
                        self.mismatch(format!(
                            "features seed {seed} chunk ({x},{z}) ({dx},{dz}) biome region: {error}"
                        ));
                        return;
                    }
                };
                let layers =
                    match generator.terrain_with_region(cx, cz, Stage::Carvers, None, &region) {
                        Ok(layers) => layers,
                        Err(error) => {
                            self.mismatch(format!(
                                "features seed {seed} chunk ({x},{z}) ({dx},{dz}) terrain: {error}"
                            ));
                            return;
                        }
                    };
                heights.push(prime_heightmaps(&layers, min_y, height));
                blocks.push(layers);
                biomes.push(region.center().sections().to_vec());
            }
        }
        let input = FeatureChunks {
            center_x: x,
            center_z: z,
            min_y,
            height,
            blocks: blocks.try_into().expect("9 chunks"),
            biomes: biomes.try_into().expect("9 chunks"),
            heights: heights.try_into().expect("9 chunks"),
            post_processing: std::array::from_fn(|_| Vec::new()),
        };
        let result = match generator.features(&input, steps, allowed.as_deref()) {
            Ok(result) => result,
            Err(error) => {
                self.mismatch(format!(
                    "features seed {seed} chunk ({x},{z}): features: {error}"
                ));
                return;
            }
        };
        if result.unsupported {
            self.skipped_chunks += 1;
            return;
        }

        for (index, (official, layers)) in expected.iter().zip(result.blocks.iter()).enumerate() {
            let dz = index as i32 / 3 - 1;
            let dx = index as i32 % 3 - 1;
            self.features_blocks += official.len() as u64;
            for (position, (&want, &have)) in
                official.iter().zip(layers.iter().flatten()).enumerate()
            {
                if want != u32::from(have) {
                    self.mismatch(format!(
                        "features seed {seed} chunk ({x},{z}) ({dx},{dz}) y {} x {} z {}: official {want}, bamboo {have}",
                        position as i32 / 256 + self.min_y,
                        (position % 256) / 16,
                        position % 16
                    ));
                    if self.mismatches.len() >= self.show * 20 {
                        break;
                    }
                }
            }
        }
        self.features_chunks += 1;
    }

    fn mismatch(&mut self, text: String) {
        if self.mismatches.len() < self.show * 20 {
            self.mismatches.push(text);
        }
    }

    fn finish(&self) -> Result<(), String> {
        println!(
            "chunkgen: {} chunks, compared {} biome cells, {} noise, {} surface, {} carvers blocks",
            self.chunks,
            self.biomes,
            self.blocks[Stage::Noise as usize],
            self.blocks[Stage::Surface as usize],
            self.blocks[Stage::Carvers as usize],
        );
        if self.features {
            println!(
                "features: {} centers, compared shape of {} blocks in 9-chunk windows, {} skipped",
                self.features_chunks, self.features_blocks, self.skipped_chunks
            );
        }
        if let Some(dimension) = self.dimension {
            let census: Vec<String> = self
                .biome_chunks
                .iter()
                .map(|(name, count)| format!("{name} {count}"))
                .collect();
            println!(
                "{} biomes by chunk: {}",
                dimension.name(),
                census.join(", ")
            );
        }
        if !self.ended {
            return Err("ChunkgenOracle.java stopped before its end line".to_owned());
        }
        println!("oracle reported {} checks", self.checks);
        if self.break_self_test {
            if self.mismatches.is_empty() {
                return Err(
                    "chunkgen self-test broke a block but reported 0 mismatches; the detector is broken"
                        .to_owned(),
                );
            }
            println!(
                "chunkgen self-test: detector works ({} mismatches from the deliberate break)",
                self.mismatches.len()
            );
            return Ok(());
        }
        if !self.mismatches.is_empty() {
            for text in &self.mismatches[..self.mismatches.len().min(self.show)] {
                println!("  {text}");
            }
            return Err(format!(
                "CHUNKGEN RESULT: {} mismatches",
                self.mismatches.len()
            ));
        }
        println!("CHUNKGEN RESULT: 0 mismatches");
        Ok(())
    }
}
