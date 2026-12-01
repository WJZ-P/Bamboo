//! `dimension-types`：用官方 26.3 的注册表对拍 Bamboo 的维度事实表。
//!
//! `DimensionTypesOracle.java` 加载原版数据包，输出 `minecraft:normal` 预设里三个维度的
//! `DimensionType` 字段、维度层的游戏性环境属性、生成器的海平面，再加上官方
//! `Level.canHaveWeather()` 和 `DimensionType.getStorageFolder` 的结果。这里拿
//! `mc_bamboo_data::dimension::DimensionFacts`、`DimensionFacts::can_have_weather` 和
//! `WorldDir::dimension_dir` 逐项比。
//!
//! `--break-self-test` 不改官方一侧，把 Bamboo 一侧分别改坏几处（世界高度、环境属性、
//! 天气判断、存档目录），每处都必须报出差异。
//!
//! Compare Bamboo's dimension fact tables with the official 26.3 registries.
//! `DimensionTypesOracle.java` prints every field of the three dimensions of the
//! `minecraft:normal` preset plus `Level.canHaveWeather()` and
//! `DimensionType.getStorageFolder`; this module compares them item by item with
//! `DimensionFacts`, `DimensionFacts::can_have_weather` and `WorldDir::dimension_dir`.
//! `--break-self-test` breaks the Bamboo side in several places and requires each to
//! be caught.

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};

use mc_bamboo_data::dimension::{BedRule, DimId, DimensionFacts, LightTest};
use mc_bamboo_storage::world_dir::WorldDir;
use serde::Deserialize;

use crate::{
    extract::{BedRuleFact, DimensionFact, LightTestFact},
    oracle::collect_log,
};

const USAGE: &str = "usage: dimension-types <java> [--break-self-test] [--show N]";
const DEFAULT_SHOW: usize = 20;

/// 官方一侧的一个维度：事实表的字段，加上两项要调官方方法的结果。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Official {
    #[serde(flatten)]
    fact: DimensionFact,
    can_have_weather: bool,
    storage_folder: String,
}

#[derive(Debug, Deserialize)]
struct Output {
    dimensions: Vec<Official>,
}

/// 故意改坏 Bamboo 一侧的地方，`--break-self-test` 逐个试。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Break {
    /// 下界的 `min_y` 加一。
    MinY,
    /// 下界的 `water_evaporates` 取反。
    Attribute,
    /// 末地的 `can_have_weather` 取反（比如漏了「不是末地」那一条）。
    Weather,
    /// 下界的存档目录换成老布局的 `DIM-1`。
    Storage,
}

impl Break {
    const ALL: [Self; 4] = [Self::MinY, Self::Attribute, Self::Weather, Self::Storage];

    fn name(self) -> &'static str {
        match self {
            Self::MinY => "min-y",
            Self::Attribute => "attribute",
            Self::Weather => "weather",
            Self::Storage => "storage",
        }
    }
}

struct Options {
    break_self_test: bool,
    show: usize,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            break_self_test: false,
            show: DEFAULT_SHOW,
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--break-self-test" => options.break_self_test = true,
                "--show" => {
                    let value = args.next().ok_or(USAGE)?;
                    options.show = value.parse().map_err(|_| USAGE)?;
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }
}

pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;
    let line = BufReader::new(stdout).lines().next();
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    if !status.success() {
        return Err(format!("DimensionTypesOracle.java failed: {status}\n{log}"));
    }
    let line = line
        .ok_or_else(|| format!("java printed nothing\n{log}"))?
        .map_err(|error| format!("cannot read java output: {error}"))?;
    let output: Output =
        serde_json::from_str(&line).map_err(|error| format!("bad JSON: {error}\n{line}"))?;
    if output.dimensions.len() != DimId::COUNT {
        return Err(format!(
            "official side printed {} dimensions, expected {}",
            output.dimensions.len(),
            DimId::COUNT
        ));
    }

    if options.break_self_test {
        for broken in Break::ALL {
            let (checks, mismatches) = compare(&output, Some(broken), 0);
            println!(
                "dimension-types break {}: {checks} checks, {mismatches} mismatches",
                broken.name()
            );
            if mismatches == 0 {
                return Err(format!("break {} was not caught", broken.name()));
            }
        }
        return Ok(());
    }

    let (checks, mismatches) = compare(&output, None, options.show);
    println!(
        "dimension-types: {} dimensions, {checks} checks, {mismatches} mismatches",
        output.dimensions.len()
    );
    if mismatches > 0 {
        return Err(format!("{mismatches} mismatches"));
    }
    Ok(())
}

/// 逐个维度、逐项比，返回（比了几项，几项不同）。
fn compare(output: &Output, broken: Option<Break>, show: usize) -> (usize, usize) {
    let mut checks = 0;
    let mut mismatches = 0;
    for (dim, official) in DimId::iter().zip(&output.dimensions) {
        let mut facts = DimensionFacts::of(dim).clone();
        let mut can_have_weather = facts.can_have_weather();
        let mut storage = relative_folder(dim);
        match (broken, dim) {
            (Some(Break::MinY), DimId::Nether) => facts.min_y += 1,
            (Some(Break::Attribute), DimId::Nether) => {
                facts.attributes.water_evaporates = !facts.attributes.water_evaporates;
            }
            (Some(Break::Weather), DimId::End) => can_have_weather = !can_have_weather,
            (Some(Break::Storage), DimId::Nether) => storage = "DIM-1".to_owned(),
            _ => {}
        }
        let mut bamboo = bamboo_items(&facts);
        bamboo.push(("can_have_weather", can_have_weather.to_string()));
        bamboo.push(("storage_folder", storage));
        let mut official_items = official_items(&official.fact);
        official_items.push(("can_have_weather", official.can_have_weather.to_string()));
        official_items.push(("storage_folder", official.storage_folder.clone()));
        for ((name, expected), (bamboo_name, actual)) in official_items.iter().zip(&bamboo) {
            debug_assert_eq!(name, bamboo_name, "两边的项要一一对齐");
            checks += 1;
            if expected != actual {
                mismatches += 1;
                if mismatches <= show {
                    eprintln!("{} {name}: official {expected}, Bamboo {actual}", dim.key());
                }
            }
        }
    }
    (checks, mismatches)
}

/// `WorldDir` 给出的维度目录，相对世界根，用 `/` 分隔。
fn relative_folder(dim: DimId) -> String {
    let root = Path::new("world");
    let dir = WorldDir::new(root).dimension_dir(dim);
    dir.strip_prefix(root)
        .map(|path| {
            path.components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        })
        .unwrap_or_else(|_| dir.display().to_string())
}

/// Bamboo 一侧的全部项，浮点数写成原始位。顺序和 [`official_items`] 一致。
fn bamboo_items(facts: &DimensionFacts) -> Vec<(&'static str, String)> {
    let attributes = &facts.attributes;
    vec![
        ("key", facts.key.to_owned()),
        ("type_key", facts.type_key.to_owned()),
        ("type_id", facts.type_id.to_string()),
        ("has_fixed_time", facts.has_fixed_time.to_string()),
        ("has_skylight", facts.has_skylight.to_string()),
        ("has_ceiling", facts.has_ceiling.to_string()),
        (
            "has_ender_dragon_fight",
            facts.has_ender_dragon_fight.to_string(),
        ),
        (
            "coordinate_scale",
            format!("{:#x}", facts.coordinate_scale.to_bits()),
        ),
        ("min_y", facts.min_y.to_string()),
        ("height", facts.height.to_string()),
        ("logical_height", facts.logical_height.to_string()),
        ("infiniburn", facts.infiniburn.to_owned()),
        (
            "ambient_light",
            format!("{:#x}", facts.ambient_light.to_bits()),
        ),
        (
            "monster_spawn_light",
            match facts.monster_spawn_light {
                LightTest::Constant(value) => format!("constant {value}"),
                LightTest::Uniform { min, max } => format!("uniform {min}..={max}"),
            },
        ),
        (
            "monster_spawn_block_light_limit",
            facts.monster_spawn_block_light_limit.to_string(),
        ),
        ("skybox", facts.skybox.to_owned()),
        ("cardinal_light", facts.cardinal_light.to_owned()),
        ("timelines", facts.timelines.to_owned()),
        ("default_clock", format!("{:?}", facts.default_clock)),
        ("sea_level", facts.sea_level.to_string()),
        ("bed_rule", bamboo_bed_rule(&attributes.bed_rule)),
        (
            "straw_bed_rule",
            bamboo_bed_rule(&attributes.straw_bed_rule),
        ),
        (
            "respawn_anchor_works",
            attributes.respawn_anchor_works.to_string(),
        ),
        ("water_evaporates", attributes.water_evaporates.to_string()),
        ("fast_lava", attributes.fast_lava.to_string()),
        ("piglins_zombify", attributes.piglins_zombify.to_string()),
        ("can_start_raid", attributes.can_start_raid.to_string()),
        ("snow_golem_melts", attributes.snow_golem_melts.to_string()),
        (
            "nether_portal_spawns_piglin",
            attributes.nether_portal_spawns_piglin.to_string(),
        ),
        (
            "increased_fire_burnout",
            attributes.increased_fire_burnout.to_string(),
        ),
        (
            "sky_light_level",
            format!("{:#x}", attributes.sky_light_level.to_bits()),
        ),
    ]
}

/// 官方一侧的全部项，顺序和 [`bamboo_items`] 一致。
fn official_items(fact: &DimensionFact) -> Vec<(&'static str, String)> {
    let attributes = &fact.attributes;
    vec![
        ("key", fact.key.clone()),
        ("type_key", fact.type_key.clone()),
        ("type_id", fact.type_id.to_string()),
        ("has_fixed_time", fact.has_fixed_time.to_string()),
        ("has_skylight", fact.has_skylight.to_string()),
        ("has_ceiling", fact.has_ceiling.to_string()),
        (
            "has_ender_dragon_fight",
            fact.has_ender_dragon_fight.to_string(),
        ),
        ("coordinate_scale", format!("{:#x}", fact.coordinate_scale)),
        ("min_y", fact.min_y.to_string()),
        ("height", fact.height.to_string()),
        ("logical_height", fact.logical_height.to_string()),
        ("infiniburn", fact.infiniburn.clone()),
        ("ambient_light", format!("{:#x}", fact.ambient_light)),
        (
            "monster_spawn_light",
            official_light_test(&fact.monster_spawn_light),
        ),
        (
            "monster_spawn_block_light_limit",
            fact.monster_spawn_block_light_limit.to_string(),
        ),
        ("skybox", fact.skybox.clone()),
        ("cardinal_light", fact.cardinal_light.clone()),
        ("timelines", fact.timelines.clone()),
        ("default_clock", format!("{:?}", fact.default_clock)),
        ("sea_level", fact.sea_level.to_string()),
        ("bed_rule", official_bed_rule(&attributes.bed_rule)),
        (
            "straw_bed_rule",
            official_bed_rule(&attributes.straw_bed_rule),
        ),
        (
            "respawn_anchor_works",
            attributes.respawn_anchor_works.to_string(),
        ),
        ("water_evaporates", attributes.water_evaporates.to_string()),
        ("fast_lava", attributes.fast_lava.to_string()),
        ("piglins_zombify", attributes.piglins_zombify.to_string()),
        ("can_start_raid", attributes.can_start_raid.to_string()),
        ("snow_golem_melts", attributes.snow_golem_melts.to_string()),
        (
            "nether_portal_spawns_piglin",
            attributes.nether_portal_spawns_piglin.to_string(),
        ),
        (
            "increased_fire_burnout",
            attributes.increased_fire_burnout.to_string(),
        ),
        (
            "sky_light_level",
            format!("{:#x}", attributes.sky_light_level),
        ),
    ]
}

fn official_light_test(test: &LightTestFact) -> String {
    match (test.constant, test.min, test.max) {
        (Some(value), None, None) => format!("constant {value}"),
        (None, Some(min), Some(max)) => format!("uniform {min}..={max}"),
        _ => format!("unsupported {test:?}"),
    }
}

fn bamboo_bed_rule(rule: &BedRule) -> String {
    format!(
        "sleep={} set_spawn={} destroy_on_use={} destroy_on_leave={} message={:?}",
        rule.can_sleep.name(),
        rule.can_set_spawn.name(),
        rule.destroy_on_use,
        rule.destroy_on_leave,
        rule.error_message
    )
}

fn official_bed_rule(rule: &BedRuleFact) -> String {
    format!(
        "sleep={} set_spawn={} destroy_on_use={} destroy_on_leave={} message={:?}",
        rule.can_sleep,
        rule.can_set_spawn,
        rule.destroy_on_use,
        rule.destroy_on_leave,
        rule.error_message.as_deref()
    )
}
