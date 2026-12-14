//! 用官方战利品表检查 `mc-bamboo-loot`。
//!
//! `LootOracle.java` 对随机方块状态、工具、爆炸半径和世界种子调用官方
//! `LootTable.getRandomItems`，箱子题再按 `fill` 把物品放进容器。每一题都带上
//! 跑完之后随机源的下一个 `nextLong`。这里用同样的参数重放，比较物品、数量、
//! 能对上的组件，以及这个 `nextLong`。
//!
//! `LootOracle.java` asks the official loot tables. This replays the same parameters
//! and compares items, counts, the components both sides can represent, and the next
//! `nextLong` from the random source.

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
};

use mc_bamboo_blocks::{
    BlockState,
    random::{LegacyRandom, RandomSource},
};
use mc_bamboo_data::{items, registries};
use mc_bamboo_loot::{
    BlockDropParams, DamageSourceView, EntityDeathParams, EntityView, EquipmentSlot,
    ExplorationMapRequest, ExplorationMapResult, LevelView, LootContainer, LootContext,
    LootFunction, LootParams, LootStack, LootTable, Position, RandomSequences, block_drops,
    enchantment_id, item_id,
};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::components::{ComponentValue, defaults};
use serde::Deserialize;
use serde_json::Value;

use crate::oracle::collect_log;

const USAGE: &str = "usage: loot-oracle <java> [--functions | --explorer | --entity-table ID] [--cases N] [--seed S] [--show N]";
const DEFAULT_SHOW: usize = 5;

#[derive(Debug, Default)]
struct Options {
    forwarded: Vec<String>,
    show: Option<usize>,
    break_function_rng: bool,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self::default();
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--entity-table" | "--cases" | "--seed" => {
                    let value = args.next().ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend([arg.to_owned(), (*value).to_owned()]);
                }
                "--functions" => options.forwarded.extend([
                    arg.to_owned(),
                    crate::workspace_root()
                        .join("tools/mc-bamboo-vanilla/java/loot-functions.json")
                        .to_string_lossy()
                        .into_owned(),
                ]),
                "--break-function-rng" => options.break_function_rng = true,
                "--explorer" => options.forwarded.push(arg.to_owned()),
                "--show" => {
                    let value = args.next().ok_or(USAGE)?;
                    options.show = Some(value.parse().map_err(|_| USAGE.to_owned())?);
                }
                _ => return Err(USAGE.to_owned()),
            }
        }
        if options.forwarded.iter().any(|arg| arg == "--functions")
            && !options.forwarded.iter().any(|arg| arg == "--cases")
        {
            options
                .forwarded
                .extend(["--cases".to_owned(), "8".to_owned()]);
        }
        Ok(options)
    }
}

#[derive(Debug, Deserialize)]
struct Line {
    kind: String,
    #[serde(default)]
    scenario: String,
    #[serde(default)]
    patch: BTreeMap<String, Value>,
    #[serde(default)]
    custom_snbt: Option<String>,
    #[serde(default)]
    slot_counts: Option<Vec<i32>>,
    #[serde(default)]
    block: Option<String>,
    #[serde(default)]
    state: u32,
    #[serde(default)]
    x: i32,
    #[serde(default)]
    y: i32,
    #[serde(default)]
    z: i32,
    #[serde(default)]
    #[serde(rename = "toolItem")]
    tool_item: i32,
    #[serde(default)]
    #[serde(rename = "toolCount")]
    tool_count: i32,
    #[serde(default)]
    enchants: Vec<EnchantJson>,
    #[serde(default)]
    explosion: Option<f32>,
    #[serde(default)]
    #[serde(rename = "worldSeed")]
    world_seed: Option<String>,
    #[serde(default)]
    table: Option<String>,
    #[serde(default)]
    seed: Option<String>,
    #[serde(default)]
    slots: usize,
    #[serde(default)]
    luck: f32,
    #[serde(default)]
    victim: Option<EntityJson>,
    #[serde(default)]
    attacker: Option<EntityJson>,
    #[serde(default, rename = "directAttacker")]
    direct_attacker: Option<EntityJson>,
    #[serde(default, rename = "damageType")]
    damage_type: i32,
    #[serde(default)]
    direct: bool,
    #[serde(default)]
    items: Vec<StackJson>,
    #[serde(default, rename = "nextLong")]
    next_long: Option<String>,
    #[serde(default, rename = "where")]
    where_: Option<String>,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    cases: usize,
    /// 燃料数值题的答案：整数、浮点数的十进制写法，或者 `missing`。
    ///
    /// The answer of a fuel number case: an int or a float in decimal, or `missing`.
    #[serde(default)]
    value: Option<String>,
    #[serde(default)]
    excluded: usize,
    /// 带 `BLOCK_ENTITY` 的方块掉落题：方块实体组件的 codec JSON。
    ///
    /// A block drop with a `BLOCK_ENTITY`: its components as codec JSON.
    #[serde(default, rename = "blockEntity")]
    block_entity: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize)]
struct EnchantJson {
    name: String,
    level: i32,
}

#[derive(Debug, Deserialize)]
struct StackJson {
    item: i32,
    count: i32,
    #[serde(default)]
    components: BTreeMap<String, Value>,
    /// 空物品堆的组件。函数写出的值和它相同，就不算战利品改过。
    ///
    /// Components of a fresh stack. A value a function wrote is unchanged when it matches.
    #[serde(default)]
    baseline: BTreeMap<String, Value>,
    #[serde(default, rename = "mapNameOverride")]
    map_name_override: bool,
}

#[derive(Debug, Deserialize)]
struct EntityJson {
    #[serde(rename = "type")]
    type_id: i32,
    living: bool,
    #[serde(rename = "onGround")]
    on_ground: bool,
    #[serde(rename = "onFire")]
    on_fire: bool,
    crouching: bool,
    sprinting: bool,
    swimming: bool,
    flying: bool,
    #[serde(rename = "fallFlying")]
    fall_flying: bool,
    baby: bool,
    #[serde(rename = "inWater")]
    in_water: bool,
    x: f64,
    y: f64,
    z: f64,
    mx: f64,
    my: f64,
    mz: f64,
    fall: f64,
    tick: i32,
    #[serde(rename = "onX")]
    on_x: i32,
    #[serde(rename = "onY")]
    on_y: i32,
    #[serde(rename = "onZ")]
    on_z: i32,
    #[serde(rename = "belowX")]
    below_x: i32,
    #[serde(rename = "belowY")]
    below_y: i32,
    #[serde(rename = "belowZ")]
    below_z: i32,
    sheep: bool,
    sheared: bool,
    raider: bool,
    #[serde(rename = "hasRaid")]
    has_raid: bool,
    captain: bool,
    #[serde(rename = "fishingHook")]
    fishing_hook: bool,
    #[serde(rename = "openWater")]
    open_water: bool,
    #[serde(default, rename = "cubeSize")]
    cube_size: Option<i32>,
    #[serde(default)]
    equipment: BTreeMap<String, StackJson>,
    /// 实体组件的 codec JSON。羊的毛色、鸡和青蛙的变种、哞菇的颜色走这里。
    ///
    /// Entity components as codec JSON. Sheep color, chicken and frog variants, and
    /// mooshroom type are compared through this map.
    #[serde(default)]
    components: BTreeMap<String, Value>,
}

#[derive(Debug, Deserialize)]
struct FunctionScenario {
    name: String,
    #[serde(default)]
    item: String,
    #[serde(default)]
    player: bool,
    #[serde(default)]
    lectern: bool,
    #[serde(default)]
    modifier: Value,
    /// 燃料数值题：按名字求一个 `context_int_provider`，上下文是 `block` 的缺省状态。
    ///
    /// A fuel number case: a `context_int_provider` by name, in the context of the default
    /// state of `block`.
    #[serde(default)]
    int_provider: Option<String>,
    /// 同上，求 `context_float_provider`。
    ///
    /// The same for a `context_float_provider`.
    #[serde(default)]
    float_provider: Option<String>,
    #[serde(default)]
    block: Option<String>,
}

#[derive(Debug, Default)]
struct Report {
    views: mc_bamboo_game::loot_world_samples::PackViews,
    functions: Vec<FunctionScenario>,
    /// 燃料数值题按哪一代求；无包时是内置的。
    ///
    /// The generation fuel number cases are evaluated in; the built-in one without packs.
    recipes: mc_bamboo_recipes::RecipeSource,
    function: usize,
    break_function_rng: bool,
    block: usize,
    chest: usize,
    entity: usize,
    excluded: usize,
    skipped: usize,
    reasons: BTreeMap<String, usize>,
    skip_reasons: BTreeMap<String, usize>,
    mismatches: Vec<String>,
    show: usize,
    summary: Option<(usize, usize)>,
}

/// 启动官方进程，边读边比较。
///
/// Starts the official process and compares each case as it arrives.
pub fn run(command: Command, args: &[&str]) -> Result<(), String> {
    run_cases(
        command,
        Options::parse(args)?,
        include_str!("../java/loot-functions.json"),
        &FlatLevel(None),
        &mc_bamboo_recipes::RecipeSource::CORE,
        Default::default(),
    )
}

pub(super) fn pack_functions(
    mut command: Command,
    folder: &std::path::Path,
    selected: &str,
    fixture: &std::path::Path,
    weather: bool,
    world: &dyn LevelView,
    recipes: &mc_bamboo_recipes::RecipeSource,
    views: mc_bamboo_game::loot_world_samples::PackViews,
) -> Result<(), String> {
    command
        .arg("--packs")
        .arg(folder)
        .arg("--selected")
        .arg(selected)
        .arg("--functions")
        .arg(fixture);
    if weather {
        command.arg("--weather");
    }
    let cases = std::fs::read_to_string(fixture).map_err(|e| e.to_string())?;
    run_cases(
        command,
        Options::parse(&["--cases", "4"])?,
        &cases,
        world,
        recipes,
        views,
    )
}

fn run_cases(
    mut command: Command,
    options: Options,
    functions: &str,
    world: &dyn LevelView,
    recipes: &mc_bamboo_recipes::RecipeSource,
    views: mc_bamboo_game::loot_world_samples::PackViews,
) -> Result<(), String> {
    let mut child = command
        .args(&options.forwarded)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;

    let mut report = Report {
        views,
        show: options.show.unwrap_or(DEFAULT_SHOW),
        functions: serde_json::from_str(functions).map_err(|error| error.to_string())?,
        recipes: recipes.clone(),
        break_function_rng: options.break_function_rng,
        ..Report::default()
    };
    let read = report.read_lines(BufReader::new(stdout), world);
    if read.is_err() {
        let _ = child.kill();
    }
    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    read.map_err(|error| format!("{error}\n{log}"))?;
    if !status.success() {
        return Err(format!("LootOracle.java failed: {status}\n{log}"));
    }
    report.finish()
}

impl Report {
    fn read_lines(
        &mut self,
        source: BufReader<impl Read>,
        world: &dyn LevelView,
    ) -> Result<(), String> {
        for line in source.lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            if !line.starts_with('{') {
                continue;
            }
            let case: Line = serde_json::from_str(&line)
                .map_err(|error| format!("bad loot oracle line: {error}: {line}"))?;
            match case.kind.as_str() {
                "summary" => self.summary = Some((case.cases, case.excluded)),
                "excluded" => self.note_excluded(&case),
                "block" | "blockEntity" => {
                    // 带方块实体的题必须真的传了组件，不然这道题就白出了。
                    // A block-entity case must actually carry its components.
                    if case.kind == "blockEntity" && case.block_entity.is_empty() {
                        return Err("blockEntity case has no block entity components".to_owned());
                    }
                    if !self.check_block(&case) {
                        self.block += 1;
                    }
                }
                "chest" | "explorer_chest" => {
                    if !self.check_chest(&case) {
                        self.chest += 1;
                    }
                }
                "number" => {
                    self.function += 1;
                    if let Err(error) = self.check_number(&case) {
                        self.mismatch(format!("{}: {error}", case.scenario));
                    }
                }
                "function" => {
                    self.function += 1;
                    if let Err(error) = self.check_function(&case, world) {
                        self.mismatch(format!("{} (seed {:?}): {error}", case.scenario, case.seed));
                    }
                }
                "entity" => {
                    if !self.check_entity(&case) {
                        self.entity += 1;
                    }
                }
                other => return Err(format!("unknown loot oracle kind {other}")),
            }
        }
        Ok(())
    }

    fn check_function(&self, case: &Line, world: &dyn LevelView) -> Result<(), String> {
        let scenario = self
            .functions
            .iter()
            .find(|scenario| scenario.name == case.scenario)
            .ok_or_else(|| format!("unknown scenario: {}", case.scenario))?;
        let item =
            item_id(&scenario.item).ok_or_else(|| format!("unknown item: {}", scenario.item))?;
        // 场景里按名字引用的修饰器、谓词和 `#标签` 按这个世界那一代解析。
        // Modifiers, predicates and `#tags` a scenario refers to by name resolve in the
        // generation of this world.
        let modifier = world
            .loot_data()
            .scope(|| LootFunction::parse(&scenario.modifier))
            .map_err(|error| error.to_string())?;
        let random = LegacyRandom::new(parse_long(case.seed.as_deref(), "seed")?);
        let mut entity = EntityView::new(registries::entity_type::PIG);
        entity.components.insert(
            "minecraft:custom_name".to_owned(),
            Value::from("Oracle Pig"),
        );
        entity.is_living = true;
        entity.equipment[EquipmentSlot::Mainhand.index()] = Some(LootStack::new(items::DIAMOND, 3));
        entity.nbt = Some(Tag::Compound(vec![(
            "CustomName".to_owned(),
            Tag::String("Oracle Pig".to_owned()),
        )]));
        entity.components.insert(
            "minecraft:pig/variant".to_owned(),
            Value::from("minecraft:temperate"),
        );
        if scenario.player {
            entity = EntityView::new(registries::entity_type::PLAYER);
            entity.player = Some(Box::default());
            entity.scoreboard_name = Some("LootOracle".into());
            if let Some(player) = &self.views.player {
                entity = player.clone();
            }
            entity.components.insert(
                "minecraft:profile".to_owned(),
                serde_json::json!({"id":[0,0,0,42],"name":"LootOracle"}),
            );
        }
        let mut params = LootParams::new(0.0).with_origin(Position::new(0.0, 0.0, 0.0));
        params.this_entity = Some(entity);
        if scenario.lectern {
            params.block_entity = self.views.lectern.clone();
        }
        params.level = Some(world);
        let slots;
        if let Some(expected) = &case.slot_counts {
            use mc_bamboo_command::{ArgumentType, StringReader};
            use mc_bamboo_protocol::item::ItemStack;
            let source = &scenario.modifier["entries"][0]["slot_source"];
            let input = source
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| source.to_string());
            let mut reader = StringReader::new(&input);
            let parsed = world
                .loot_data()
                .scope(|| ArgumentType::SlotSource.parse(&mut reader))
                .map_err(|e| format!("container source {e:?}"))?;
            let mc_bamboo_command::Value::SlotSource(source) = parsed else {
                return Err("missing container source".into());
            };
            let contents = BTreeMap::from([
                (0, ItemStack::new(items::STONE, 2)),
                (1, ItemStack::empty()),
                (2, ItemStack::new(items::DIAMOND, 3)),
            ]);
            let counts: Vec<_> = source
                .matching_ids(&contents)
                .iter()
                .filter_map(|id| contents.get(id).map(|stack| stack.count))
                .collect();
            if counts != *expected {
                return Err(format!("slot counts {counts:?} vs {expected:?}"));
            }
            slots = contents
                .values()
                .map(LootStack::from_game_stack)
                .collect::<Vec<_>>();
            params.container_slots = Some(&slots);
        }
        let context = LootContext::new(&params, &random);
        let output = modifier
            .apply(LootStack::new(item, 1), &context)
            .map_err(|error| error.to_string())?;
        if let Some(text) = &case.custom_snbt {
            let mut expected = mc_bamboo_nbt::parse_snbt(text).map_err(|e| e.to_string())?;
            let patch = mc_bamboo_game::loot_stack(&output).patch();
            let Some(ComponentValue::CustomData(data)) =
                patch.get(registries::data_component_type::CUSTOM_DATA)
            else {
                return Err("missing assembled custom_data".into());
            };
            let mut actual = Tag::Compound(data.clone());
            sort_custom_keys(&mut expected);
            sort_custom_keys(&mut actual);
            if expected != actual {
                return Err(format!(
                    "assembled custom_data {:?} vs {:?}",
                    actual, expected
                ));
            }
        }
        if self.break_function_rng && case.scenario == "set_random_dyes" {
            let _ = random.next_long();
        }
        let next = random.next_long();
        let expected_next = parse_long(case.next_long.as_deref(), "nextLong")?;
        if (output.item, output.count) != (case.tool_item, case.tool_count)
            || output.components != case.patch
            || next != expected_next
        {
            return Err(format!(
                "item {} x{} / {} x{}; patch {:?} / {:?}; RNG {next} / {expected_next}",
                output.item,
                output.count,
                case.tool_item,
                case.tool_count,
                output.components,
                case.patch
            ));
        }
        Ok(())
    }

    /// 燃料数值题：走熔炉 / 酿造台读数的那条路（这一代带着自己的求值就用它，否则是写死的
    /// 内置数值），和官方按名字查注册表再求值的结果比。
    ///
    /// A fuel number case: the path furnaces and brewing stands read numbers through (the
    /// generation's own evaluation when it carries one, the hard-coded built-in numbers
    /// otherwise) against the official lookup by name and evaluation.
    fn check_number(&self, case: &Line) -> Result<(), String> {
        use mc_bamboo_recipes::{FuelStation, built_in_fuel_float, built_in_fuel_int};
        let scenario = self
            .functions
            .iter()
            .find(|scenario| scenario.name == case.scenario)
            .ok_or_else(|| format!("unknown scenario: {}", case.scenario))?;
        let station = match scenario.block.as_deref() {
            Some("minecraft:furnace") => FuelStation::Furnace,
            Some("minecraft:blast_furnace") => FuelStation::BlastFurnace,
            Some("minecraft:smoker") => FuelStation::Smoker,
            Some("minecraft:brewing_stand") => FuelStation::BrewingStand,
            other => return Err(format!("unknown station block {other:?}")),
        };
        let expected = case.value.as_deref().ok_or("missing value")?;
        let numbers = self.recipes.fuel_numbers();
        let same = if let Some(key) = &scenario.int_provider {
            let ours = match numbers {
                Some(numbers) => numbers.int(key, station),
                None => built_in_fuel_int(key, station),
            };
            match ours {
                Some(ours) => expected.parse() == Ok(ours),
                None => expected == "missing",
            }
        } else if let Some(key) = &scenario.float_provider {
            let ours = match numbers {
                Some(numbers) => numbers.float(key, station),
                None => built_in_fuel_float(key, station),
            };
            match ours {
                Some(ours) => expected.parse() == Ok(ours),
                None => expected == "missing",
            }
        } else {
            return Err("not a number scenario".to_owned());
        };
        if same {
            Ok(())
        } else {
            Err(format!("official {expected}, ours differs"))
        }
    }

    fn note_excluded(&mut self, case: &Line) {
        self.excluded += 1;
        let reason = classify(case.reason.as_deref().unwrap_or(""));
        *self.reasons.entry(reason.clone()).or_default() += 1;
        if reason == "other" {
            self.mismatch(format!(
                "excluded {} {}: {}",
                case.where_.as_deref().unwrap_or("?"),
                case.table.as_deref().unwrap_or("?"),
                case.reason.as_deref().unwrap_or("")
            ));
        }
    }

    /// 返回 `true` 表示这题依赖还没做的功能，不算差异。
    ///
    /// Returns true when the case needs a feature this crate does not implement.
    fn check_block(&mut self, case: &Line) -> bool {
        let world_seed = match parse_long(case.world_seed.as_deref(), "worldSeed") {
            Ok(seed) => seed,
            Err(error) => {
                self.mismatch(error);
                return false;
            }
        };
        let expected_next = match parse_long(case.next_long.as_deref(), "nextLong") {
            Ok(value) => value,
            Err(error) => {
                self.mismatch(error);
                return false;
            }
        };
        let tool = match tool_stack(case) {
            Ok(tool) => tool,
            Err(error) => {
                self.mismatch(error);
                return false;
            }
        };
        let sequences = RandomSequences::new(world_seed);
        let fallback = LegacyRandom::new(world_seed);
        let level = FlatLevel(None);
        let params = BlockDropParams {
            state: BlockState(case.state),
            pos: (case.x, case.y, case.z),
            level: &level,
            block_entity: (!case.block_entity.is_empty()).then(|| {
                mc_bamboo_loot::BlockEntityView {
                    nbt: None,
                    components: case.block_entity.clone(),
                }
            }),
            breaker: None,
            tool: Some(tool),
            explosion_radius: case.explosion,
            luck: 0.0,
        };
        let our_block = BlockState(case.state).block().name;
        if let Some(official_block) = case.block.as_deref()
            && official_block != our_block
        {
            self.mismatch(format!(
                "state {} is {official_block} officially and {our_block} in bamboo",
                case.state
            ));
            return false;
        }
        let dropped = match block_drops(&params, Some(&sequences), &fallback) {
            Ok(dropped) => dropped,
            Err(error) => {
                return self.note_runtime(
                    &format!(
                        "block state {} at ({}, {}, {})",
                        case.state, case.x, case.y, case.z
                    ),
                    &error.to_string(),
                );
            }
        };
        let table_name = mc_bamboo_data::loot::block_loot_table(
            mc_bamboo_blocks::BlockState(case.state).block().name,
        );
        let next = match table_name.and_then(|name| LootTable::from_name(name).ok()) {
            Some(table) => match table.random_sequence() {
                Some(name) => sequences.get(name).next_long(),
                None => fallback.next_long(),
            },
            None => fallback.next_long(),
        };
        self.compare_stacks(
            &format!("block state {} seed {world_seed}", case.state),
            &case.items,
            &dropped,
            false,
        );
        if next != expected_next {
            self.mismatch(format!(
                "block state {} seed {world_seed}: nextLong official {expected_next}, bamboo {next}",
                case.state
            ));
        }
        false
    }

    fn check_chest(&mut self, case: &Line) -> bool {
        let Some(table_name) = case.table.as_deref() else {
            self.mismatch("chest case is missing the table name".to_owned());
            return false;
        };
        let seed = match parse_long(case.seed.as_deref(), "seed") {
            Ok(seed) => seed,
            Err(error) => {
                self.mismatch(error);
                return false;
            }
        };
        let expected_next = match parse_long(case.next_long.as_deref(), "nextLong") {
            Ok(value) => value,
            Err(error) => {
                self.mismatch(error);
                return false;
            }
        };
        let table = match LootTable::from_name(table_name) {
            Ok(table) => table,
            Err(error) => {
                self.mismatch(format!("{table_name}: {error}"));
                return false;
            }
        };
        let level = FlatLevel((case.kind == "explorer_chest").then_some(table_name));
        let params = LootParams {
            level: Some(&level),
            origin: Some(Position::new(
                f64::from(case.x) + 0.5,
                f64::from(case.y) + 0.5,
                f64::from(case.z) + 0.5,
            )),
            luck: case.luck,
            ..LootParams::default()
        };
        let random = LegacyRandom::new(seed);
        let mut container = SlotContainer {
            slots: vec![LootStack::empty(); case.slots],
        };
        if let Err(error) = table.fill_with_source(&mut container, &params, &random) {
            return self.note_runtime(&format!("{table_name} seed {seed}"), &error.to_string());
        }
        let next = random.next_long();
        self.compare_stacks(
            &format!("{table_name} seed {seed}"),
            &case.items,
            &container.slots,
            true,
        );
        if next != expected_next {
            self.mismatch(format!(
                "{table_name} seed {seed}: nextLong official {expected_next}, bamboo {next}"
            ));
        }
        false
    }

    /// 实体死亡。`seed == 0` 走 `entity_death_drops`，非零种子用同一套参数和 `LegacyRandom`。
    ///
    /// Entity death. Seed 0 goes through `entity_death_drops`. A non-zero seed uses the same
    /// parameters and a `LegacyRandom`, which is what that entry creates internally.
    fn check_entity(&mut self, case: &Line) -> bool {
        let Some(table_name) = case.table.as_deref() else {
            self.mismatch("entity case is missing the table name".to_owned());
            return false;
        };
        let Some(victim) = case.victim.as_ref() else {
            self.mismatch(format!("{table_name}: missing victim"));
            return false;
        };
        let world_seed = match parse_long(case.world_seed.as_deref(), "worldSeed") {
            Ok(seed) => seed,
            Err(error) => {
                self.mismatch(error);
                return false;
            }
        };
        let seed = match parse_long(case.seed.as_deref(), "seed") {
            Ok(seed) => seed,
            Err(error) => {
                self.mismatch(error);
                return false;
            }
        };
        let expected_next = match parse_long(case.next_long.as_deref(), "nextLong") {
            Ok(value) => value,
            Err(error) => {
                self.mismatch(error);
                return false;
            }
        };
        let victim_view = match entity_view(victim) {
            Ok(view) => view,
            Err(error) => {
                self.mismatch(format!("{table_name}: {error}"));
                return false;
            }
        };
        let attacking = match optional_entity(case.attacker.as_ref()) {
            Ok(view) => view,
            Err(error) => {
                self.mismatch(format!("{table_name}: {error}"));
                return false;
            }
        };
        let direct = match optional_entity(case.direct_attacker.as_ref()) {
            Ok(view) => view,
            Err(error) => {
                self.mismatch(format!("{table_name}: {error}"));
                return false;
            }
        };
        let sequences = RandomSequences::new(world_seed);
        let fallback = LegacyRandom::new(world_seed);
        let level = FlatLevel(None);
        let params = EntityDeathParams {
            entity: victim_view,
            origin: Position::new(victim.x, victim.y, victim.z),
            damage_source: DamageSourceView {
                damage_type: case.damage_type,
                direct_entity: direct.clone().map(Box::new),
                source_entity: attacking.clone().map(Box::new),
                is_direct: case.direct,
            },
            attacking_entity: attacking,
            direct_attacking_entity: direct,
            last_damage_player: None,
            luck: 0.0,
            level: Some(&level),
        };
        let dropped = if seed == 0 {
            match mc_bamboo_loot::entity_death_drops(
                table_name,
                &params,
                seed,
                Some(&sequences),
                &fallback,
            ) {
                Ok(dropped) => dropped,
                Err(error) => {
                    return self
                        .note_runtime(&format!("{table_name} seed {seed}"), &error.to_string());
                }
            }
        } else {
            let table = match LootTable::from_name(table_name) {
                Ok(table) => table,
                Err(error) => {
                    self.mismatch(format!("{table_name}: {error}"));
                    return false;
                }
            };
            let random = LegacyRandom::new(seed);
            match table.get_random_items(&params.loot_params(), &random) {
                Ok(dropped) => {
                    let next = random.next_long();
                    self.compare_stacks(
                        &format!("{table_name} seed {seed}"),
                        &case.items,
                        &dropped,
                        false,
                    );
                    if next != expected_next {
                        self.mismatch(format!(
                            "{table_name} seed {seed}: nextLong official {expected_next}, bamboo {next}"
                        ));
                    }
                    return false;
                }
                Err(error) => {
                    return self
                        .note_runtime(&format!("{table_name} seed {seed}"), &error.to_string());
                }
            }
        };
        let table = match LootTable::from_name(table_name) {
            Ok(table) => table,
            Err(error) => {
                self.mismatch(format!("{table_name}: {error}"));
                return false;
            }
        };
        let next = match table.random_sequence() {
            Some(name) => sequences.get(name).next_long(),
            None => fallback.next_long(),
        };
        self.compare_stacks(
            &format!("{table_name} seed {seed}"),
            &case.items,
            &dropped,
            false,
        );
        if next != expected_next {
            self.mismatch(format!(
                "{table_name} seed {seed}: nextLong official {expected_next}, bamboo {next}"
            ));
        }
        false
    }

    /// 求值碰到还没做的功能时记成跳过，其它错误记成差异。返回值表示是不是跳过。
    ///
    /// An unimplemented feature skips the case. Any other error is a mismatch.
    /// The return value is true when the case was skipped.
    fn note_runtime(&mut self, label: &str, error: &str) -> bool {
        if error.contains("unsupported") {
            self.skipped += 1;
            let reason = if error.len() > 160 {
                error[..160].to_owned()
            } else {
                error.to_owned()
            };
            *self.skip_reasons.entry(reason).or_default() += 1;
            true
        } else {
            self.mismatch(format!("{label}: bamboo failed: {error}"));
            false
        }
    }

    fn compare_stacks(
        &mut self,
        label: &str,
        official: &[StackJson],
        bamboo: &[LootStack],
        slots: bool,
    ) {
        if official.len() != bamboo.len() {
            self.mismatch(format!(
                "{label}: {} official stacks, bamboo {}",
                official.len(),
                bamboo.len()
            ));
            return;
        }
        for (index, (official, bamboo)) in official.iter().zip(bamboo).enumerate() {
            let place = if slots {
                format!("slot {index}")
            } else {
                format!("stack {index}")
            };
            // 数量不大于 0 时 `ItemStack.getItem()` 返回空气，`getCount()` 返回 0，组件也不再可见。
            // A non-positive count makes `ItemStack.getItem()` return air, `getCount()` return 0,
            // and the components disappear.
            let (bamboo_item, bamboo_count, bamboo_components) = if bamboo.is_empty() {
                (items::AIR, 0, BTreeMap::new())
            } else {
                (
                    bamboo.item,
                    bamboo.count,
                    normalize_components(&bamboo.components),
                )
            };
            if official.item != bamboo_item || official.count != bamboo_count {
                self.mismatch(format!(
                    "{label} {place}: official {}:{}, bamboo {bamboo_item}:{bamboo_count}",
                    official.item, official.count
                ));
                continue;
            }
            let mut official_components = normalize_components(&official.components);
            let map_name = official_components
                .contains_key("minecraft:map_id")
                .then(|| official_components.remove("minecraft:item_name"))
                .flatten();
            let mut bamboo_components = strip_baseline(
                &bamboo_components,
                &normalize_components(&official.baseline),
            );
            if map_name.is_some() {
                // 和缺省名走同一个真实物品组件检查，要求翻译键逐字相同。
                // Check an explicit map name through the same component path as a default name.
                let explicit = bamboo_components.remove("minecraft:item_name").is_some();
                if explicit != official.map_name_override {
                    self.mismatch(format!(
                        "{label} {place}: explorer map name override differs"
                    ));
                }
            }
            if official_components != bamboo_components {
                self.mismatch(format!(
                    "{label} {place}: components official {official_components:?}, bamboo {bamboo_components:?}"
                ));
                continue;
            }
            // 战利品组件还要能转成真正的物品堆。转换会按存档 `Codec` 解一遍，
            // 解不开的组件在这一层就露出来。
            // The components must also convert into a real item stack through the
            // persistent codec; an unsupported component shows up here.
            let converted = mc_bamboo_game::loot_stack(bamboo);
            if converted.item != bamboo_item || converted.count != bamboo_count {
                self.mismatch(format!(
                    "{label} {place}: converted stack {}:{} differs from {bamboo_item}:{bamboo_count}",
                    converted.item, converted.count
                ));
            }
            let patch = converted.patch();
            if let Some(expected) = official_components.get("minecraft:map_id") {
                use registries::data_component_type as kinds;
                if !matches!(patch.get(kinds::MAP_ID),
                    Some(ComponentValue::MapId(id)) if expected.as_i64() == Some(i64::from(*id)))
                    || !matches!(
                        patch.get(kinds::MAP_DECORATIONS),
                        Some(ComponentValue::MapDecorations(_))
                    )
                {
                    self.mismatch(format!(
                        "{label} {place}: explorer map components lost in conversion"
                    ));
                }
                let name = match defaults::resolve(converted.item, &patch, kinds::ITEM_NAME) {
                    Some(ComponentValue::ItemName(name)) => match name.tag() {
                        Tag::Compound(entries) => {
                            entries.iter().find_map(|(key, value)| match value {
                                Tag::String(text) if key == "translate" => Some(text.as_str()),
                                _ => None,
                            })
                        }
                        _ => None,
                    },
                    _ => None,
                };
                if name != map_name.as_ref().and_then(Value::as_str) {
                    self.mismatch(format!(
                        "{label} {place}: explorer map name differs: {name:?}"
                    ));
                }
            }
            if !official_components.is_empty() && patch.entries().is_empty() {
                self.mismatch(format!(
                    "{label} {place}: all {} loot components were dropped by the conversion",
                    official_components.len()
                ));
            }
        }
    }

    fn mismatch(&mut self, message: String) {
        if self.mismatches.len() < self.show {
            self.mismatches.push(message);
        } else {
            self.mismatches.push(String::new());
        }
    }

    fn finish(self) -> Result<(), String> {
        let shown: Vec<&str> = self
            .mismatches
            .iter()
            .filter(|line| !line.is_empty())
            .map(String::as_str)
            .collect();
        let hidden = self.mismatches.len().saturating_sub(shown.len());
        let compared = self.block + self.chest + self.entity + self.function;
        println!(
            "loot oracle: {compared} compared ({} block, {} chest, {} entity, {} function), {} excluded, {} skipped, {} mismatched",
            self.block,
            self.chest,
            self.entity,
            self.function,
            self.excluded,
            self.skipped,
            self.mismatches.len()
        );
        if !self.reasons.is_empty() {
            println!("excluded by reason:");
            for (reason, count) in &self.reasons {
                println!("  {count} {reason}");
            }
        }
        if !self.skip_reasons.is_empty() {
            println!("skipped by reason:");
            for (reason, count) in &self.skip_reasons {
                println!("  {count} {reason}");
            }
        }
        for line in &shown {
            println!("  {line}");
        }
        if hidden > 0 {
            println!("  ... {hidden} more");
        }
        let Some((cases, excluded)) = self.summary else {
            return Err("LootOracle.java did not print a summary".to_owned());
        };
        let received = compared + self.skipped + self.excluded;
        if cases != received || excluded != self.excluded {
            return Err(format!(
                "summary says {cases} cases and {excluded} excluded, counted {received} and {}",
                self.excluded
            ));
        }
        if !self.mismatches.is_empty() {
            return Err(format!(
                "{} loot cases differ from the official tables",
                self.mismatches.len()
            ));
        }
        Ok(())
    }
}

fn parse_long(text: Option<&str>, what: &str) -> Result<i64, String> {
    let text = text.ok_or_else(|| format!("missing {what}"))?;
    text.parse()
        .map_err(|_| format!("{what} is not a long: {text}"))
}

fn tool_stack(case: &Line) -> Result<LootStack, String> {
    let mut tool = if case.tool_count <= 0 {
        LootStack::empty()
    } else {
        LootStack::new(case.tool_item, case.tool_count)
    };
    for enchant in &case.enchants {
        let id = enchantment_id(&enchant.name)
            .ok_or_else(|| format!("unknown enchantment {}", enchant.name))?;
        tool.enchant(id, enchant.level);
    }
    Ok(tool)
}

/// 扣掉和物品原型相同的组件。官方 `changedComponents` 用的是同一条规则。
///
/// Drops components that match the item prototype. Official `changedComponents` uses the same rule.
fn strip_baseline(
    components: &BTreeMap<String, Value>,
    baseline: &BTreeMap<String, Value>,
) -> BTreeMap<String, Value> {
    components
        .iter()
        .filter(|(key, value)| baseline.get(*key) != Some(*value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

/// 名字组件官方是文本对象，两边都收成纯文本再比。
///
/// Name components are text objects. Both sides are reduced to plain text.
fn normalize_components(components: &BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    let mut normalized = BTreeMap::new();
    for (key, value) in components {
        let value = match key.as_str() {
            "minecraft:custom_name" | "minecraft:item_name" => {
                Value::String(plain_text(value).unwrap_or_else(|| value.to_string()))
            }
            _ => value.clone(),
        };
        normalized.insert(key.clone(), value);
    }
    normalized
}

fn plain_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Object(map) => map.get("text").and_then(Value::as_str).map(str::to_owned),
        _ => None,
    }
}

fn classify(reason: &str) -> String {
    // 造实体失败要先认出来。堆栈里常带 `getChunkSource`，不能算成结构搜索。
    // Entity construction fails first. Those stacks often mention `getChunkSource`
    // and are not structure searches.
    if reason.contains("entity setup") {
        return if reason.contains("no entity type") {
            "entity setup: no type".to_owned()
        } else if reason.contains("create returned null") {
            "entity setup: create returned null".to_owned()
        } else if reason.contains("NullPointerException") {
            "entity setup: NullPointerException".to_owned()
        } else {
            "entity setup: other".to_owned()
        };
    }
    if reason.contains("getRaidAt") || reason.contains("RaidManager") {
        return "raid lookup".to_owned();
    }
    if reason.contains("findNearestMapStructure")
        || reason.contains("ExplorationMapFunction")
        || reason.contains("structureManager")
        || reason.contains("StructureManager")
    {
        return "structure search".to_owned();
    }
    let snippet: String = reason.chars().take(180).collect();
    format!("other: {snippet}")
}

fn optional_entity(json: Option<&EntityJson>) -> Result<Option<EntityView>, String> {
    json.map(entity_view).transpose()
}

/// 把官方实体快照收成 `EntityView`。字段和 `EntityFlagsPredicate` 读的是同一组。
///
/// Turns the official entity snapshot into an `EntityView`. The flags are the ones
/// `EntityFlagsPredicate` reads.
fn entity_view(json: &EntityJson) -> Result<EntityView, String> {
    let mut entity = EntityView::new(json.type_id);
    entity.is_living = json.living;
    entity.is_on_ground = json.on_ground;
    entity.is_on_fire = json.on_fire;
    entity.is_sneaking = json.crouching;
    entity.is_sprinting = json.sprinting;
    entity.is_swimming = json.swimming;
    entity.is_flying = json.flying;
    entity.is_baby = json.baby;
    entity.is_in_water = json.in_water;
    entity.is_fall_flying = json.fall_flying;
    entity.position = Some(Position::new(json.x, json.y, json.z));
    entity.movement = Some(Position::new(json.mx, json.my, json.mz));
    entity.fall_distance = Some(json.fall);
    entity.tick_count = Some(json.tick);
    entity.on_pos = Some((json.on_x, json.on_y, json.on_z));
    entity.movement_affected_by_pos = Some((json.below_x, json.below_y, json.below_z));
    entity.is_sheep = json.sheep;
    entity.sheep_sheared = json.sheared;
    entity.components.clone_from(&json.components);
    entity.is_raider = json.raider;
    entity.has_raid = json.has_raid;
    entity.is_captain = json.captain;
    entity.is_fishing_hook = json.fishing_hook;
    entity.in_open_water = json.open_water;
    entity.cube_mob_size = json.cube_size;
    for (name, stack) in &json.equipment {
        let slot = equipment_slot(name)?;
        entity.equipment[slot.index()] = Some(stack_from_parts(stack)?);
    }
    Ok(entity)
}

fn stack_from_parts(stack: &StackJson) -> Result<LootStack, String> {
    let mut item = if stack.count <= 0 {
        LootStack::empty()
    } else {
        LootStack::new(stack.item, stack.count)
    };
    for (name, value) in &stack.components {
        item.set_component(name, value.clone());
    }
    Ok(item)
}

fn equipment_slot(name: &str) -> Result<EquipmentSlot, String> {
    Ok(match name {
        "mainhand" => EquipmentSlot::Mainhand,
        "offhand" => EquipmentSlot::Offhand,
        "feet" => EquipmentSlot::Feet,
        "legs" => EquipmentSlot::Legs,
        "chest" => EquipmentSlot::Chest,
        "head" => EquipmentSlot::Head,
        "body" => EquipmentSlot::Body,
        "saddle" => EquipmentSlot::Saddle,
        other => return Err(format!("unknown equipment slot {other}")),
    })
}

/// 空世界：空气、平原、不下雨、亮度 15。和 `LootOracle.java` 的假世界一致。
///
/// Empty world: air, plains, no weather, light 15. Matches the fake level in `LootOracle.java`.
struct FlatLevel<'a>(Option<&'a str>);

impl LevelView for FlatLevel<'_> {
    fn score(&self, holder: &str, objective: &str) -> Option<Option<i32>> {
        Some((holder == "LootOracle" && objective == "oracle").then_some(6))
    }

    fn command_storage(&self, name: &str) -> Option<Tag> {
        Some(Tag::Compound(if name == "minecraft:oracle" {
            vec![("Counter".to_owned(), Tag::Long(4_294_967_301))]
        } else {
            Vec::new()
        }))
    }

    fn environment_attribute(&self, name: &str, _: Option<(i32, i32, i32)>) -> Option<Value> {
        match name {
            "minecraft:visual/cloud_height" => Some(Value::from(2.5)),
            "minecraft:gameplay/water_evaporates" => Some(Value::Bool(true)),
            _ => None,
        }
    }

    fn is_loaded(&self, _x: i32, _y: i32, _z: i32) -> Option<bool> {
        Some(true)
    }

    fn block_state(&self, _x: i32, _y: i32, _z: i32) -> Option<BlockState> {
        Some(BlockState::AIR)
    }

    fn biome(&self, _x: i32, _y: i32, _z: i32) -> Option<i32> {
        Some(
            registries::biome::NAMES
                .iter()
                .position(|name| *name == "minecraft:plains")
                .unwrap_or(0) as i32,
        )
    }

    fn can_see_sky(&self, _x: i32, _y: i32, _z: i32) -> Option<bool> {
        Some(true)
    }

    fn is_raining(&self) -> Option<bool> {
        Some(false)
    }

    fn is_thundering(&self) -> Option<bool> {
        Some(false)
    }

    fn day_time(&self) -> Option<i64> {
        Some(0)
    }

    fn game_time(&self) -> Option<i64> {
        Some(0)
    }

    fn dimension(&self) -> Option<&'static str> {
        Some("minecraft:overworld")
    }

    fn exploration_map(
        &self,
        request: &ExplorationMapRequest<'_>,
    ) -> mc_bamboo_loot::Result<Option<ExplorationMapResult>> {
        let Some(table) = self.0 else {
            return Ok(None);
        };
        assert_eq!(request.origin, (1, 64, 2));
        assert_eq!(request.search_radius, 50);
        if table.contains("abandoned_camp") {
            assert_eq!(request.zoom, 2);
            assert!(request.skip_existing_chunks);
        } else {
            assert_eq!(request.destination, "#minecraft:on_treasure_maps");
            assert_eq!(request.zoom, 1);
            assert!(!request.skip_existing_chunks);
        }
        Ok(Some(ExplorationMapResult {
            map_id: 0,
            target_x: 1234,
            target_z: -567,
        }))
    }

    fn light(&self, _x: i32, _y: i32, _z: i32) -> Option<i32> {
        Some(15)
    }

    fn is_smokey(&self, _x: i32, _y: i32, _z: i32) -> Option<bool> {
        Some(false)
    }
}

struct SlotContainer {
    slots: Vec<LootStack>,
}

impl LootContainer for SlotContainer {
    fn slot_count(&self) -> usize {
        self.slots.len()
    }

    fn is_slot_empty(&self, slot: usize) -> bool {
        self.slots[slot].is_empty()
    }

    fn set_slot(&mut self, slot: usize, stack: LootStack) {
        self.slots[slot] = stack;
    }
}

// 复合标签的键序不参与相等比较，列表顺序和每个标签的类型都参与。
// Compound key order is immaterial. List order and all tag types are significant.
fn sort_custom_keys(tag: &mut Tag) {
    match tag {
        Tag::Compound(entries) => {
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, child) in entries {
                sort_custom_keys(child);
            }
        }
        Tag::List(values) => values.iter_mut().for_each(sort_custom_keys),
        _ => {}
    }
}
