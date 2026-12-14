//! `natural-spawn`：把自然刷怪的加权选择和组大小与官方逐个对拍。
//!
//! `NaturalSpawnOracle.java` 对每个群系的每个 `MobCategory` 用固定种子的官方
//! `RandomSource` 跑 8 次 `WeightedList.getRandom` + `IntProvider.sample`，再输出一个
//! 「之后 `nextInt(1000)`」的指纹；另外把 0..15 交给官方 `Util.shuffle`。
//! Bamboo 侧用生成的刷怪表和同一套取数顺序重放，挑中的生物、组大小、打乱结果和指纹
//! 都要逐个相同。`--break-self-test` 故意改坏一项确认会被抓到。
//! 随机起点和区块中心距离也由官方方法给出，Bamboo 用运行时的实现重放。
//! `dark` 行是三个维度的 `Monster.isDarkEnoughToSpawn`，Bamboo 用
//! [`natural::dark_enough_to_spawn`] 和同一个种子重放，结果和指纹都要相同；
//! `--break-self-test` 时第一道 `dark` 题换成另一个维度的设置算，确认维度规则被比到了。
//!
//! `natural-spawn`: compare the weighted spawn selection and group sizes against
//! vanilla. `NaturalSpawnOracle.java` runs `WeightedList.getRandom` plus
//! `IntProvider.sample` eight times per biome and category with a seeded official
//! `RandomSource` and appends a `nextInt(1000)` fingerprint, and shuffles 0..15 with
//! vanilla `Util.shuffle`. Bamboo replays the same draws over the exported tables and
//! must match the picked type, the count, the shuffled order and the fingerprint.
//! `--break-self-test` corrupts one pick to prove the detector works.
//! Vanilla also supplies the random origin and chunk distance for runtime replay.

use std::process::Command;

use mc_bamboo_blocks::entity::mob::natural;
use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_data::spawning::{
    self, MobCategory, MobSpawnerDef, STRUCTURE_SPAWN_OVERRIDES, SpawnOverrideBox,
};
use serde_json::Value;

mod dimension_spawn;

const USAGE: &str = "usage: natural-spawn <java> [--show N] [--break-self-test]";
const DEFAULT_SHOW: usize = 8;

#[derive(Debug)]
struct Options {
    show: usize,
    break_self_test: bool,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            show: DEFAULT_SHOW,
            break_self_test: false,
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--show" => {
                    options.show = args.next().ok_or(USAGE)?.parse().map_err(|_| USAGE)?;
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
    cases: u64,
    mismatches: Vec<String>,
}

/// 启动官方 `NaturalSpawnOracle.java`，逐行重放。
///
/// Launch the official `NaturalSpawnOracle.java` and replay every line.
pub fn run(mut command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    let output = command
        .output()
        .map_err(|error| format!("cannot run java: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "NaturalSpawnOracle.java failed: {}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let text = String::from_utf8(output.stdout)
        .map_err(|error| format!("oracle stdout is not UTF-8: {error}"))?;

    let mut stats = Stats::default();
    let mut first = true;
    let mut first_dark = true;
    let mut dark_dimensions = std::collections::BTreeSet::new();
    let mut dimension_spawns = dimension_spawn::Coverage::default();
    let mut ocean_nautilus = 0;
    let mut coverage = BiomeCoverage::default();
    let mut panda_scenes = std::collections::BTreeSet::new();
    let mut order = SpawnOrder::default();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let value: Value =
            serde_json::from_str(line).map_err(|error| format!("bad oracle line: {error}"))?;
        let kind = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or("oracle line has no type")?;
        // 海洋群系的刷怪表里应当有 `minecraft:nautilus`，而且 Bamboo 已经建模。
        // Ocean spawn tables should contain `minecraft:nautilus`, modelled by Bamboo.
        if kind == "pick"
            && value["biome"]
                .as_str()
                .is_some_and(|name| name.contains("ocean"))
            && let Some(settings) = value["biome"].as_str().and_then(spawning::by_biome_name)
        {
            for row in settings.categories {
                if row.entries.iter().any(|entry| {
                    mc_bamboo_data::registries::entity_type::name_of(entry.entity_type)
                        == Some("minecraft:nautilus")
                }) {
                    ocean_nautilus += 1;
                    if mc_bamboo_blocks::entity::mob::MobType::by_entity_type(
                        mc_bamboo_data::registries::entity_type::NAUTILUS,
                    ) != Some(mc_bamboo_blocks::entity::mob::MobType::Nautilus)
                    {
                        stats.mismatches.push(
                            "nautilus is in an ocean spawn table but Bamboo cannot spawn it"
                                .to_owned(),
                        );
                    }
                }
            }
        }
        let mismatch = match kind {
            "bamboo_jungle_panda" => {
                let grass = value["grass"].as_bool().ok_or("missing panda floor")?;
                let water = value["water"].as_bool().ok_or("missing panda fluid")?;
                panda_scenes.insert((grass, water));
                let [mut placement, rules] =
                    mc_bamboo_game::replay_panda_spawn_checks(grass, water);
                if options.break_self_test && !grass && !water {
                    placement = false;
                }
                (value["placement"] != placement || value["rules"] != rules).then(|| format!(
                    "bamboo_jungle panda grass={grass} water={water} placement/rules: official {}/{}, game {placement}/{rules}",
                    value["placement"], value["rules"]))
            }
            "spawn_order" => order.check(&value, options.break_self_test)?,
            "biome_table" => coverage.check(&value, options.break_self_test)?,
            "pick" => replay_pick(
                &value,
                options.break_self_test && std::mem::take(&mut first),
            )?,
            "structureOverride" => replay_structure_override(&value)?,
            "shuffle" => replay_shuffle(&value, options.break_self_test && first)?,
            "origin" => replay_origin(&value)?,
            "chunk_distance" => replay_chunk_distance(&value)?,
            "dimension_spawn" => {
                dimension_spawns.replay_dimension(value, options.break_self_test)?
            }
            "portal_spawn" => dimension_spawns.replay_portal(value)?,
            "dark" => {
                let broken = options.break_self_test && first_dark;
                first_dark = false;
                if let Some(dimension) = value["dimension"].as_str() {
                    dark_dimensions.insert(dimension.to_owned());
                }
                replay_dark(&value, broken)?
            }
            other => return Err(format!("unexpected oracle line type {other}")),
        };
        stats.cases += 1;
        if let Some(message) = mismatch {
            stats.mismatches.push(message);
        }
    }
    if ocean_nautilus == 0 && !options.break_self_test {
        return Err("natural-spawn saw no ocean nautilus spawn entries".to_owned());
    }
    if dark_dimensions.len() != mc_bamboo_data::dimension::DimId::COUNT {
        return Err(format!(
            "natural-spawn saw monster-light cases for {dark_dimensions:?} only"
        ));
    }
    println!("natural-spawn: {ocean_nautilus} ocean nautilus tables covered");
    if panda_scenes.len() != 4 {
        return Err(format!(
            "expected 4 panda scenes, got {}",
            panda_scenes.len()
        ));
    }
    if order.step != 18 {
        return Err(format!(
            "expected 18 spawn order frames, got {}",
            order.step
        ));
    }
    if coverage.entries == 0 {
        return Err("natural-spawn saw no biome spawn entries".to_owned());
    }
    println!(
        "natural-spawn: {} biome entries, {} mob types",
        coverage.entries,
        coverage.mobs.len()
    );
    dimension_spawns.verify()?;
    finish(stats, &options)
}

#[derive(Default)]
struct SpawnOrder {
    tracker: mc_bamboo_game::SpawnOrderReplay,
    step: i64,
}

impl SpawnOrder {
    fn check(&mut self, value: &Value, broken: bool) -> Result<Option<String>, String> {
        let step = self.step;
        if value["step"] != step {
            return Err(format!("missing spawn order step {step}"));
        }
        self.step += 1;
        let centers: Vec<[i32; 2]> = serde_json::from_value(value["centers"].clone())
            .map_err(|e| format!("bad spawn centers: {e}"))?;
        let positions = centers.iter().map(|&[x, z]| {
            (
                Vec3::new(f64::from(x) * 16.0 + 8.0, 0.0, f64::from(z) * 16.0 + 8.0),
                false,
            )
        });
        let mut chunks = mc_bamboo_game::spawning_chunk_candidates(positions, |p| {
            (p.x * 31 + p.z).rem_euclid(5) != 1
        });
        let count = self.tracker.order(&centers, &mut chunks);
        if value["count"] != count {
            return Ok(Some(format!(
                "spawn order {step} expected {} candidates, got {count}",
                value["count"]
            )));
        }
        if broken && step == 0 {
            chunks.sort_unstable();
        }
        let pack = |p: &ChunkPos| (i64::from(p.z) << 32) | i64::from(p.x as u32);
        let before: Vec<_> = chunks.iter().map(pack).collect();
        let random = mc_bamboo_blocks::LegacyRandom::new(42 + step);
        mc_bamboo_blocks::shuffle(&random, &mut chunks);
        let shuffled: Vec<_> = chunks.iter().map(pack).collect();
        let after = random.next_int(1000);
        for (key, actual) in [("before", before), ("shuffled", shuffled)] {
            let expected: Vec<i64> =
                serde_json::from_value(value[key].clone()).map_err(|e| e.to_string())?;
            if expected != actual {
                let at = expected
                    .iter()
                    .zip(&actual)
                    .take_while(|(a, b)| a == b)
                    .count();
                return Ok(Some(format!(
                    "spawn order {step} {key}[{at}] official {:?}, game {:?}, lengths {}/{}",
                    expected.get(at),
                    actual.get(at),
                    expected.len(),
                    actual.len()
                )));
            }
        }
        Ok((value["after"] != after).then(|| format!("spawn order {step}: next draw differs")))
    }
}

#[derive(Default)]
struct BiomeCoverage {
    entries: usize,
    mobs: std::collections::BTreeSet<i32>,
}

impl BiomeCoverage {
    fn check(&mut self, value: &Value, break_self_test: bool) -> Result<Option<String>, String> {
        use mc_bamboo_blocks::entity::{Entity, mob::MobType};
        use mc_bamboo_data::registries::entity_type;

        let biome = value["biome"].as_str().ok_or("missing biome")?;
        let category = value["category"].as_str().ok_or("missing category")?;
        let table = biome_table(biome, category)?;
        let random = mc_bamboo_blocks::LegacyRandom::new(42);
        let mut entries = Vec::new();
        for entry in table {
            let id = entry.entity_type;
            let kind =
                MobType::by_entity_type(id).filter(|_| !(break_self_test && self.entries == 0));
            self.entries += 1;
            let Some(kind) = kind else {
                return Ok(Some(format!(
                    "{biome}: unmodelled spawn {:?}",
                    entity_type::name_of(id)
                )));
            };
            let mob = Entity::by_mob_type(kind, Vec3::default());
            self.mobs.insert(id);
            entries.push(serde_json::json!([
                entity_type::name_of(mob.kind.entity_type()),
                entry.weight,
                entry.min,
                entry.max,
                natural::sample(entry, &random)
            ]));
        }
        let after = random.next_int(1000);
        if value["entries"] != Value::Array(entries) || value["after"] != after {
            return Ok(Some(format!(
                "{biome} {category:?}: spawn table or random state differs"
            )));
        }
        Ok(None)
    }
}

/// `Monster.isDarkEnoughToSpawn` 在某个维度、某组亮度下的结果和之后的取数指纹。
/// `break_self_test` 时故意换成另一个维度的 `MonsterSettings`。
///
/// `Monster.isDarkEnoughToSpawn` in one dimension for one set of light levels, plus the
/// fingerprint draw. `break_self_test` deliberately uses the overworld settings.
fn replay_dark(value: &Value, break_self_test: bool) -> Result<Option<String>, String> {
    let int = |name: &str| {
        value
            .get(name)
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("dark line missing {name}"))
    };
    let key = value
        .get("dimension")
        .and_then(Value::as_str)
        .ok_or("dark line missing dimension")?;
    let mut dimension = mc_bamboo_data::dimension::DimensionFacts::by_key(key)
        .ok_or_else(|| format!("unknown dimension {key}"))?;
    if break_self_test {
        dimension = if dimension.dim == mc_bamboo_data::dimension::DimId::Overworld {
            &mc_bamboo_data::dimension::NETHER
        } else {
            &mc_bamboo_data::dimension::OVERWORLD
        };
    }
    let sky = i32::try_from(int("sky")?).map_err(|error| error.to_string())?;
    let block = i32::try_from(int("block")?).map_err(|error| error.to_string())?;
    let darken = i32::try_from(int("darken")?).map_err(|error| error.to_string())?;
    let thundering = value
        .get("thundering")
        .and_then(Value::as_bool)
        .ok_or("dark line missing thundering")?;
    let official = value
        .get("dark")
        .and_then(Value::as_bool)
        .ok_or("dark line missing dark")?;
    let after = int("after")?;
    let random = mc_bamboo_blocks::LegacyRandom::new(int("seed")?);
    let raw = || block.max(sky - if thundering { 10 } else { darken });
    let ours = natural::dark_enough_to_spawn(dimension, &random, || sky, || block, raw);
    let ours_after = i64::from(random.next_int(1000));
    if ours != official || ours_after != after {
        return Ok(Some(format!(
            "dark {key} sky={sky} block={block} darken={darken} thunder={thundering}: \
             official {official}/{after}, Bamboo {ours}/{ours_after}"
        )));
    }
    Ok(None)
}

/// 官方结构覆盖表的抽选和组大小，逐位比 Bamboo 生成的表（含空表不取随机数）。
///
/// Vanilla structure-override picks and group sizes, replayed over the generated
/// Bamboo table (empty lists draw nothing).
fn replay_structure_override(value: &Value) -> Result<Option<String>, String> {
    let structure = value
        .get("structure")
        .and_then(Value::as_str)
        .ok_or("structureOverride line missing structure")?;
    let category_name = value
        .get("category")
        .and_then(Value::as_str)
        .ok_or("structureOverride line missing category")?;
    let bounding = value
        .get("bounding")
        .and_then(Value::as_str)
        .ok_or("structureOverride line missing bounding")?;
    let seed = value
        .get("seed")
        .and_then(Value::as_i64)
        .ok_or("structureOverride line missing seed")?;
    let category = MobCategory::ALL
        .into_iter()
        .find(|category| category.facts().name == category_name)
        .ok_or_else(|| format!("unknown mob category {category_name}"))?;
    let row = STRUCTURE_SPAWN_OVERRIDES
        .iter()
        .find(|row| row.structure == structure && row.category == category)
        .ok_or_else(|| format!("missing generated override {structure}/{category_name}"))?;
    let want_bounding = match row.bounding {
        SpawnOverrideBox::Structure => "full",
        SpawnOverrideBox::Piece => "piece",
    };
    if want_bounding != bounding {
        return Ok(Some(format!(
            "{structure}/{category_name}: official box {bounding}, Bamboo {want_bounding}"
        )));
    }
    Ok(replay_draws(
        structure,
        category_name,
        row.spawns,
        seed,
        value,
        false,
    ))
}

/// `pick` 和结构覆盖共用的逐位重放：加权抽选 + 组大小 + 之后一次取数指纹。
///
/// Shared bit-for-bit replay for `pick` and structure overrides: weighted pick,
/// group size, then a fingerprint draw.
fn replay_draws(
    name: &str,
    category_name: &str,
    table: &[MobSpawnerDef],
    seed: i64,
    value: &Value,
    break_self_test: bool,
) -> Option<String> {
    let official = value.get("picks")?.as_array()?;
    let random = mc_bamboo_blocks::LegacyRandom::new(seed);
    let mut ours = Vec::new();
    for _index in 0..official.len() {
        let Some(picked) = natural::pick(table, &random) else {
            ours.push(("empty".to_owned(), 0));
            continue;
        };
        let count = natural::sample(picked, &random);
        let entity = mc_bamboo_data::registries::entity_type::name_of(picked.entity_type)
            .unwrap_or("<unknown>")
            .to_owned();
        ours.push((entity, count));
    }
    let after = random.next_int(1000);
    let want_after = value.get("after")?.as_i64()?;

    let mut problems = Vec::new();
    for (index, entry) in official.iter().enumerate() {
        let (want_type, want_count) = if let Some(array) = entry.as_array() {
            (
                array
                    .first()
                    .and_then(Value::as_str)
                    .unwrap_or("empty")
                    .to_owned(),
                array.get(1).and_then(Value::as_i64).unwrap_or(0),
            )
        } else {
            ("empty".to_owned(), 0)
        };
        let (have_type, have_count) = ours.get(index).cloned().unwrap_or_default();
        let broken = break_self_test && index == 0;
        if broken || want_type != have_type || want_count != i64::from(have_count) {
            problems.push(format!(
                "{name}/{category_name} seed {seed} pick {index}: official {want_type} x{want_count}, game {have_type} x{have_count}"
            ));
        }
    }
    if i64::from(after) != want_after {
        problems.push(format!(
            "{name}/{category_name} seed {seed}: official after {want_after}, game {after}"
        ));
    }
    if problems.is_empty() {
        None
    } else {
        Some(problems.join("; "))
    }
}

fn replay_origin(value: &Value) -> Result<Option<String>, String> {
    let seed = value["seed"].as_i64().ok_or("origin seed missing")?;
    let empty = value["empty"]
        .as_bool()
        .ok_or("origin empty flag missing")?;
    let want = value["positions"]
        .as_array()
        .ok_or("origin positions missing")?;
    let random = mc_bamboo_blocks::LegacyRandom::new(seed);
    let ours: Vec<_> = (0..want.len())
        .map(|_| {
            let pos = natural::random_pos_within(&random, ChunkPos::new(-3, 2), -64, |x, z| {
                if empty { -64 } else { 64 + (x & 15) - (z & 15) }
            });
            serde_json::json!([pos.x, pos.y, pos.z])
        })
        .collect();
    let after = random.next_int(1000);
    Ok((ours != *want || value["after"] != after).then(|| {
        format!(
            "origin seed {seed} empty {empty}: official {want:?} then {}, game {ours:?} then {after}",
            value["after"]
        )
    }))
}

fn replay_chunk_distance(value: &Value) -> Result<Option<String>, String> {
    let x = value["x"].as_f64().ok_or("chunk distance x missing")?;
    let z = value["z"].as_f64().ok_or("chunk distance z missing")?;
    let want = value["close"]
        .as_bool()
        .ok_or("chunk distance outcome missing")?;
    let ours = natural::is_close_to_spawn_chunk(Vec3::new(x, 999.0, z), ChunkPos::new(-3, 2));
    Ok((want != ours)
        .then(|| format!("chunk distance at ({x}, {z}): official {want}, game {ours}")))
}

fn biome_table(biome: &str, category_name: &str) -> Result<&'static [MobSpawnerDef], String> {
    let category = MobCategory::ALL
        .into_iter()
        .find(|category| category.facts().name == category_name)
        .ok_or_else(|| format!("unknown mob category {category_name}"))?;
    let settings =
        spawning::by_biome_name(biome).ok_or_else(|| format!("unknown biome {biome}"))?;
    let table: &[MobSpawnerDef] = settings
        .categories
        .iter()
        .find(|row| row.category == category.index() as u8)
        .map_or(&[], |row| row.entries);
    Ok(table)
}

fn replay_pick(value: &Value, break_self_test: bool) -> Result<Option<String>, String> {
    let biome = value
        .get("biome")
        .and_then(Value::as_str)
        .ok_or("pick line missing biome")?;
    let category_name = value
        .get("category")
        .and_then(Value::as_str)
        .ok_or("pick line missing category")?;
    let seed = value
        .get("seed")
        .and_then(Value::as_i64)
        .ok_or("pick line missing seed")?;
    let table = biome_table(biome, category_name)?;
    value
        .get("picks")
        .and_then(Value::as_array)
        .ok_or("pick line missing picks")?;
    value
        .get("after")
        .and_then(Value::as_i64)
        .ok_or("pick line missing after")?;
    Ok(replay_draws(
        biome,
        category_name,
        table,
        seed,
        value,
        break_self_test,
    ))
}

fn replay_shuffle(value: &Value, break_self_test: bool) -> Result<Option<String>, String> {
    let seed = value
        .get("seed")
        .and_then(Value::as_i64)
        .ok_or("shuffle line missing seed")?;
    let size = value
        .get("size")
        .and_then(Value::as_u64)
        .ok_or("shuffle line missing size")? as usize;
    let want: Vec<usize> = value
        .get("order")
        .and_then(Value::as_array)
        .ok_or("shuffle line missing order")?
        .iter()
        .map(|entry| entry.as_u64().unwrap_or(0) as usize)
        .collect();
    let random = mc_bamboo_blocks::LegacyRandom::new(seed);
    let mut ours: Vec<usize> = (0..size).collect();
    mc_bamboo_blocks::shuffle(&random, &mut ours);
    if break_self_test {
        ours.swap(0, 1);
    }
    Ok((ours != want)
        .then(|| format!("shuffle size {size} seed {seed}: official {want:?}, game {ours:?}")))
}

fn finish(stats: Stats, options: &Options) -> Result<(), String> {
    let count = stats.mismatches.len();
    println!("natural-spawn: {} cases, {} mismatches", stats.cases, count);
    if options.break_self_test {
        for message in stats.mismatches.iter().take(options.show) {
            eprintln!("  MISMATCH {message}");
        }
        if count == 0 {
            return Err(
                "self-test broke a pick but natural-spawn reported 0 mismatches; the detector is broken"
                    .to_owned(),
            );
        }
        println!(
            "natural-spawn self-test: detector works ({count} mismatches from the deliberate break)"
        );
        return Ok(());
    }
    if stats.cases == 0 {
        return Err("natural-spawn compared no cases".to_owned());
    }
    if count != 0 {
        for message in stats.mismatches.iter().take(options.show) {
            eprintln!("  MISMATCH {message}");
        }
        return Err(format!("natural-spawn found {count} mismatches"));
    }
    println!("natural-spawn: 0 mismatches");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_parse_and_reject_unknown() {
        assert!(Options::parse(&["--show", "3"]).unwrap().show == 3);
        assert!(
            Options::parse(&["--break-self-test"])
                .unwrap()
                .break_self_test
        );
        assert!(Options::parse(&["--bogus"]).is_err());
    }
}
