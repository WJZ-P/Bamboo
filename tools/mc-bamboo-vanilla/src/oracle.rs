//! 用官方代码检查 `mc-bamboo-blocks`。
//!
//! `BlockOracle.java` 在 JVM 里运行官方的 `useItemOn`、`useItem`、`destroyBlock`、计划刻和流体的流动，
//! 有的题之后再走几个游戏刻，一题一行写到 stdout。这里边读边在同样的场景里重放，比较
//! `InteractionResult`、世界的变化、破坏事件、物品栏里多出的物品和范围内还排着的计划刻，
//! 方块和流体的计划刻是两条队列，各自按执行顺序比较。
//! 题目不落盘，20 万题的输出有一百多 MB。
//!
//! 一题的结论是下面四种之一：
//!
//! - `pass`：和官方完全一致。
//! - `fail`：不一致，碰过的方块类都移植了，这是真的 bug。`panic` 永远算这一种。
//! - `blocked`：不一致，但是碰过还没移植的类，现在还判断不了。题目的类自己没移植时这也是待办。
//! - `excluded`：不比较，原因在 [`Rule`] 的表里，运行结束时打印。
//!
//! `fail`，或者题目的类还没移植却和官方不一致，退出码都不是 0。现在全部类都移植了，`blocked` 不会出现，
//! 升级版本多出新类时它才回来。
//!
//! 那时想单独检查一个类可以加 `--pure`：场景里只放已经移植的方块，结果里就没有 `blocked` 了。

mod cauldron_hand;
mod lines;
mod replay;
mod report;

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap},
    io::{BufRead, BufReader, Read},
    panic::{self, AssertUnwindSafe},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
};

use mc_bamboo_blocks::{
    BlockState, behaviour::is_ported, state::HORIZONTAL_FACING, world::MAX_CHAINED_NEIGHBOR_UPDATES,
};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{
    Block, BlockAncestor, BlockClass, Item, block_id_of_state, blocks, items, version,
};

use lines::{Case, ContainerStack, Header, Kind, Line, Mine, SoundPlay, Tick};
use replay::{FLUID_NAMES, Replayed, Scheduled, replay};
use report::{Mismatch, Report};

/// 同时留着的官方日志行数，只在 JVM 失败时打印。
const LOG_TAIL: usize = 60;
/// `--show` 的默认值。
const DEFAULT_SHOW: usize = 3;

const USAGE: &str = "usage: oracle <java> [--cases N] [--seed S] [--only <block or class>] [--pure] [--case I] [--show N] [--show-blocked] [--rule name=value] [--weather clear|rain|thunder] [--clock-ticks N] [--dimension overworld|the_nether|the_end] [--biome <biome>] [--redstone-cache]";

/// 不比较的内容。每一条都有原因，第 4 章要求排除的内容进最后的报告。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    AnalogInput,
    EntityRandom,
    RandomLoop,
    RandomPositional,
    Explosion,
    Worldgen,
    ImpossibleScene,
    ItemUseOn,
    CanDestroyBlock,
    RandomDelay,
    CommandTick,
    TimerTick,
    EntityTick,
    EntityRandomTick,
    EntityTrigger,
    EntitySound,
    BlockEntityEvent,
}

impl Rule {
    pub const ALL: [Self; 17] = [
        Self::AnalogInput,
        Self::EntityRandom,
        Self::RandomLoop,
        Self::RandomPositional,
        Self::Explosion,
        Self::Worldgen,
        Self::ImpossibleScene,
        Self::ItemUseOn,
        Self::CanDestroyBlock,
        Self::RandomDelay,
        Self::CommandTick,
        Self::TimerTick,
        Self::EntityTick,
        Self::EntityRandomTick,
        Self::EntityTrigger,
        Self::EntitySound,
        Self::BlockEntityEvent,
    ];

    pub const fn name(self) -> &'static str {
        match self {
            Self::AnalogInput => "analog input",
            Self::EntityRandom => "entity random",
            Self::RandomLoop => "random loop",
            Self::RandomPositional => "positional random",
            Self::Explosion => "explosion",
            Self::Worldgen => "worldgen",
            Self::ImpossibleScene => "impossible scene",
            Self::ItemUseOn => "item useOn",
            Self::CanDestroyBlock => "canDestroyBlock",
            Self::RandomDelay => "random delay",
            Self::CommandTick => "command tick",
            Self::TimerTick => "timer tick",
            Self::EntityTick => "entity tick",
            Self::EntityRandomTick => "entity random tick",
            Self::EntityTrigger => "entity trigger",
            Self::EntitySound => "entity sound",
            Self::BlockEntityEvent => "block entity event",
        }
    }

    pub const fn reason(self) -> &'static str {
        match self {
            Self::AnalogInput => {
                "case: a comparator read a block entity Bamboo keeps no contents for \
                 (a lectern), or a clicked comparator re-reading such an input"
            }
            Self::EntityRandom => {
                "case: the outcome changed with the player's own random source, Bamboo has none"
            }
            Self::RandomLoop => {
                "case: extreme values of the player's random source made the official code spin"
            }
            Self::RandomPositional => {
                "case: the official code asked for a position derived random source"
            }
            Self::Explosion => {
                "case: explosions in random cases are out of scope (respawn anchors outside \
                 the Nether, beds in the Nether and the End); the fixed dimension cases run them"
            }
            Self::Worldgen => {
                "case: the official code reached world generation Bamboo does not place live \
                 (natural spawning)"
            }
            Self::ImpossibleScene => {
                "case: a half of a broken structure made the official code throw"
            }
            Self::ItemUseOn => {
                "case: the click reached a non block item whose own useOn is not ported"
            }
            Self::CanDestroyBlock => {
                "case: Item.canDestroyBlock refused, the caller checks it before destroy_block"
            }
            Self::RandomDelay => {
                "tick delay: the player's random source picked it, position and type are compared"
            }
            Self::CommandTick => "tick: command blocks run commands, out of scope",
            Self::TimerTick => {
                "tick: growth, hatching and time of day timers are out of scope (eggs, creaking hearts)"
            }
            Self::EntityTick => "tick: only entities trigger or read this tick, none are simulated",
            Self::EntityRandomTick => "random tick: nether portals spawning piglins",
            Self::EntityTrigger => {
                "scope: plates, detector rails, tripwires, targets, sculk sensors, lightning rods \
                 and primed TNT need entities, projectiles, vibrations or lightning"
            }
            Self::EntitySound => {
                "compare: a spawn egg or mob bucket is still compared; the mob's own spawn sound \
                 (registry name minecraft:entity.<that entity>., and the player is not skipped) \
                 has its pitch ignored because vanilla's entity random is unseeded"
            }
            Self::BlockEntityEvent => {
                "scope: the official outcome contains a vault block-entity sound or state event \
                 3015-3017; a vault that did not fire one is still compared"
            }
        }
    }

    /// `skip` 行的原因前缀对应的规则。`exception:` 不在这里：那是假世界的 bug，要算失败。
    ///
    /// `untick:<类名>` 是 flow 题往后跑时碰到了范围外的计划刻，`unrandom:<类名>` 是 chunk 题碰到了
    /// 范围外的随机刻，都按那个类的规则计数。
    fn of_skip(reason: &str) -> Option<Self> {
        let (prefix, detail) = reason.split_once(':')?;
        match prefix {
            "random-entity" => Some(Self::EntityRandom),
            "random-loop" => Some(Self::RandomLoop),
            "random-positional" => Some(Self::RandomPositional),
            "explosion" => Some(Self::Explosion),
            "worldgen" => Some(Self::Worldgen),
            "impossible" => Some(Self::ImpossibleScene),
            "untick" => rule_of_class(OUT_OF_SCOPE_TICKS, detail),
            "unrandom" => rule_of_class(OUT_OF_SCOPE_RANDOM_TICKS, detail),
            _ => None,
        }
    }
}

/// 表里官方类名是 `name` 的那一项的规则。
fn rule_of_class(table: &[(BlockAncestor, Rule)], name: &str) -> Option<Rule> {
    table
        .iter()
        .find(|(ancestor, _)| format!("{ancestor:?}") == name)
        .map(|&(_, rule)| rule)
}

/// 不在范围里的随机刻：这些类的 random 题不比较，chunk 题要随机刻到它们时整题排除。
const OUT_OF_SCOPE_RANDOM_TICKS: &[(BlockAncestor, Rule)] =
    &[(BlockAncestor::NetherPortalBlock, Rule::EntityRandomTick)];

/// 第 1 章第 5 条以外的计划刻：这些方块排的刻不比较，它们的 `tick` 题也不比较，
/// `settle` 或 flow 题往后跑时执行它们的话整题排除。以后做了其中某一种时，把它从表里删掉，比较就打开了。
const OUT_OF_SCOPE_TICKS: &[(BlockAncestor, Rule)] = &[
    (BlockAncestor::CommandBlock, Rule::CommandTick),
    (BlockAncestor::SnifferEggBlock, Rule::TimerTick),
    (BlockAncestor::DriedGhastBlock, Rule::TimerTick),
    (BlockAncestor::CreakingHeartBlock, Rule::TimerTick),
    (BlockAncestor::DetectorRailBlock, Rule::EntityTick),
];

/// 这条规则排除了哪些类的计划刻或者随机刻，打印排除表时用。
fn tick_classes(rule: Rule) -> Vec<BlockAncestor> {
    OUT_OF_SCOPE_TICKS
        .iter()
        .chain(OUT_OF_SCOPE_RANDOM_TICKS)
        .filter(|(_, entry)| *entry == rule)
        .map(|&(ancestor, _)| ancestor)
        .collect()
}

/// 没有移植 `useOn` 的非方块物品类，官方类名和原因。点击轮到这些物品时不比较。
///
/// 斧子、锄头、锹（类就是 `Item`，靠 `block_transformer` 组件）、打火石、火焰弹、蜜脾、剪刀、末影之眼、
/// 调试棒、刷子、骨粉和三种药水（水瓶浇泥）移植了，照常比较。桶、玻璃瓶和睡莲走 `Item.use`，不经过 `useOn`，所以不在这张表里。
const UNPORTED_ITEM_USE_ON: &[(&str, &str)] = &[
    ("SpawnEggItem", "spawns an entity"),
    ("ArmorStandItem", "spawns an entity"),
    ("CushionItem", "spawns an entity"),
    ("EndCrystalItem", "spawns an entity"),
    ("FireworkRocketItem", "spawns an entity"),
    ("HangingEntityItem", "spawns an entity"),
    ("ItemFrameItem", "spawns an entity"),
    ("LeadItem", "spawns an entity"),
    ("MinecartItem", "spawns an entity"),
    (
        "CompassItem",
        "a lodestone only changes the held item, no block",
    ),
    ("MapItem", "banner markers live in the map data, no block"),
];

/// 物品类不在 [`UNPORTED_ITEM_USE_ON`] 里时是 `None`。
fn unported_item_use_on(class: &str) -> Option<&'static str> {
    UNPORTED_ITEM_USE_ON
        .iter()
        .find(|(name, _)| *name == class)
        .map(|&(_, reason)| reason)
}

/// 这个方块的计划刻不在比较的范围里时，返回原因。
fn tick_exclusion(block: &Block) -> Option<Rule> {
    class_exclusion(OUT_OF_SCOPE_TICKS, block)
}

/// 这个方块的随机刻不在比较的范围里时，返回原因。
fn random_tick_exclusion(block: &Block) -> Option<Rule> {
    class_exclusion(OUT_OF_SCOPE_RANDOM_TICKS, block)
}

/// 方块的类或者它的父类在表里时，返回那一项的规则。
fn class_exclusion(table: &[(BlockAncestor, Rule)], block: &Block) -> Option<Rule> {
    let ancestors = block.class.ancestors();
    table
        .iter()
        .find(|(ancestor, _)| ancestors.contains(ancestor))
        .map(|&(_, rule)| rule)
}

/// 命令行参数。`--cases`、`--seed`、`--only`、`--case` 原样交给 `BlockOracle.java`。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Options {
    forwarded: Vec<String>,
    pure: bool,
    show: usize,
    show_blocked: bool,
    /// 打开时方块逻辑走带缓存的入口，热点阈值 0（第一次就录）。
    redstone_cache: bool,
}

impl Options {
    fn parse(args: &[&str]) -> Result<Self, String> {
        let mut options = Self {
            forwarded: Vec::new(),
            pure: false,
            show: DEFAULT_SHOW,
            show_blocked: false,
            redstone_cache: false,
        };
        let mut args = args.iter();
        while let Some(&arg) = args.next() {
            match arg {
                "--cases" | "--seed" | "--only" | "--case" | "--weather" | "--clock-ticks"
                | "--dimension" | "--biome" => {
                    let value = args.next().ok_or(USAGE)?;
                    options
                        .forwarded
                        .extend([arg.to_owned(), (*value).to_owned()]);
                }
                "--rule" => {
                    let value = args.next().ok_or(USAGE)?;
                    let (name, setting) = value.split_once('=').ok_or(USAGE)?;
                    if name.is_empty() || setting.is_empty() {
                        return Err(USAGE.to_owned());
                    }
                    options
                        .forwarded
                        .extend([arg.to_owned(), (*value).to_owned()]);
                }
                "--show" => {
                    let value = args.next().ok_or(USAGE)?;
                    options.show = value.parse().map_err(|_| USAGE)?;
                }
                "--pure" => options.pure = true,
                "--show-blocked" => options.show_blocked = true,
                "--redstone-cache" => options.redstone_cache = true,
                _ => return Err(USAGE.to_owned()),
            }
        }
        Ok(options)
    }

    /// 交给 `BlockOracle.java` 的参数。
    fn java_args(&self) -> Vec<String> {
        let mut args = self.forwarded.clone();
        if self.pure {
            args.extend(["--avoid".to_owned(), unported_classes().join(",")]);
        }
        args.extend(["--untick".to_owned(), class_names(OUT_OF_SCOPE_TICKS)]);
        args.extend([
            "--unrandom".to_owned(),
            class_names(OUT_OF_SCOPE_RANDOM_TICKS),
        ]);
        args
    }

    /// 重现一道题要带的参数：除了题数和题号，别的都要和原来相同。
    fn rerun_args(&self) -> String {
        let mut args = Vec::new();
        for pair in self.forwarded.chunks(2) {
            if pair[0] == "--only"
                || pair[0] == "--weather"
                || pair[0] == "--clock-ticks"
                || pair[0] == "--dimension"
                || pair[0] == "--biome"
            {
                args.extend_from_slice(pair);
            }
        }
        if self.pure {
            args.push("--pure".to_owned());
        }
        if self.redstone_cache {
            args.push("--redstone-cache".to_owned());
        }
        args.join(" ")
    }
}

/// 表里的类名，逗号隔开。官方类名就是 `BlockAncestor` 的变体名。
fn class_names(table: &[(BlockAncestor, Rule)]) -> String {
    table
        .iter()
        .map(|(ancestor, _)| format!("{ancestor:?}"))
        .collect::<Vec<_>>()
        .join(",")
}

/// 还没移植的类的名字，官方类名就是 `BlockClass` 的变体名。
fn unported_classes() -> Vec<String> {
    let mut names: Vec<String> = blocks::BLOCKS
        .iter()
        .filter(|block| !is_ported(block.class))
        .map(|block| format!("{:?}", block.class))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// 名字到方块和物品的表。这些名字来自另一个进程，生成文件过期时查不到。
pub struct Names {
    blocks: HashMap<&'static str, &'static Block>,
    items: HashMap<&'static str, (i32, &'static Item)>,
}

impl Names {
    fn new() -> Self {
        Self {
            blocks: blocks::BLOCKS
                .iter()
                .map(|block| (block.name, block))
                .collect(),
            items: items::ITEMS
                .iter()
                .zip(0..)
                .map(|(item, id)| (item.name, (id, item)))
                .collect(),
        }
    }

    fn block(&self, name: &str) -> Result<&'static Block, String> {
        self.blocks
            .get(name)
            .copied()
            .ok_or_else(|| format!("unknown block {name}, are the generated files stale?"))
    }

    /// 物品的注册表 ID 和物品。
    pub fn item(&self, name: &str) -> Result<(i32, &'static Item), String> {
        self.items
            .get(name)
            .copied()
            .ok_or_else(|| format!("unknown item {name}, are the generated files stale?"))
    }
}

thread_local! {
    /// 正在重放一道题。这时的 panic 算这道题失败，别的 panic 是这个工具自己的 bug。
    static REPLAYING: Cell<bool> = const { Cell::new(false) };
    /// 重放时最近一次 panic 的内容，`catch_unwind` 拿到的负载没有位置。
    static LAST_PANIC: RefCell<String> = const { RefCell::new(String::new()) };
}

/// 重放时的 panic 记下来放进报告，不打印。
fn capture_replay_panics() {
    let default_hook = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        if REPLAYING.get() {
            LAST_PANIC.set(info.to_string());
        } else {
            default_hook(info);
        }
    }));
}

/// 启动官方进程，一边读题一边比较。`command` 已经是能运行 `BlockOracle.java` 的命令。
pub fn run(command: Command, args: &[&str]) -> Result<(), String> {
    let options = Options::parse(args)?;
    if options.pure {
        println!("--pure: scenes only hold ported classes and water");
    }
    // 没有 --weather / --clock-ticks 时依次跑晴天、下雨、打雷、夜晚四批，
    // 晴天题和以前完全一样。显式给了其中任一项就只跑用户指定的那一批。
    // 下界和末地没有天气、时间固定，只跑一批。
    //
    // With neither --weather nor --clock-ticks, run clear, rain, thunder and
    // night batches; the clear batch is unchanged. Any explicit weather or
    // clock option selects just that one batch. The Nether and the End have
    // neither weather nor a day cycle, so they run one batch.
    let other_dimension = options.forwarded.chunks(2).any(|pair| {
        pair[0] == "--dimension" && !matches!(pair[1].as_str(), "overworld" | "minecraft:overworld")
    });
    let weather_batches: Vec<Vec<String>> = if other_dimension
        || options
            .forwarded
            .chunks(2)
            .any(|pair| pair[0] == "--weather" || pair[0] == "--clock-ticks")
    {
        Vec::new()
    } else {
        vec![
            vec!["--weather".to_owned(), "rain".to_owned()],
            vec!["--weather".to_owned(), "thunder".to_owned()],
            vec!["--clock-ticks".to_owned(), "18000".to_owned()],
            vec![
                "--clock-ticks".to_owned(),
                "18000".to_owned(),
                "--weather".to_owned(),
                "thunder".to_owned(),
            ],
        ]
    };
    run_batch(&command, &options, Vec::new())?;
    for batch in weather_batches {
        run_batch(&command, &options, batch)?;
    }
    if let Some(batch) = turtle_egg_batch(&options, other_dimension) {
        run_batch(&command, &options, batch)?;
    }
    for batch in biome_batches(&options, other_dimension) {
        run_batch(&command, &options, batch)?;
    }
    Ok(())
}

fn extra_batch_for(options: &Options, other_dimension: bool, names: &[&str]) -> bool {
    !other_dimension
        && options
            .forwarded
            .chunks(2)
            .all(|pair| match pair[0].as_str() {
                "--weather" | "--clock-ticks" | "--biome" | "--case" => false,
                "--only" => names.contains(&pair[1].as_str()),
                _ => true,
            })
}

/// 18000 刻的夜间批还没到海龟蛋必定开裂的时间。
/// The regular night batch at 18000 precedes the guaranteed turtle egg hatch window.
fn turtle_egg_batch(options: &Options, other_dimension: bool) -> Option<Vec<String>> {
    extra_batch_for(
        options,
        other_dimension,
        &["turtle_egg", "minecraft:turtle_egg", "TurtleEggBlock"],
    )
    .then(|| {
        let mut batch = vec![
            "--clock-ticks".to_owned(),
            "21500".to_owned(),
            "--only".to_owned(),
            "turtle_egg".to_owned(),
        ];
        if !options.forwarded.chunks(2).any(|pair| pair[0] == "--cases") {
            batch.extend(["--cases".to_owned(), "1000".to_owned()]);
        }
        batch
    })
}

/// 骨粉在草方块上长的花按 `Level.getBiome` 挑，平原批只覆盖平原的花表。花表不同的另外九种
/// 群系（`#can_spawn_from_bone_meal` 展开后各不相同：普通森林、温暖、桦木林、樱花林、繁花森林、
/// 草甸、苍白之园、沼泽，加上一朵花也没有的恶地）各跑一批只出草方块的题。
///
/// Bone meal on grass picks its flowers by `Level.getBiome`, and the plains batches cover only
/// the plains list. Nine more biomes whose expanded `#can_spawn_from_bone_meal` lists all differ
/// (default forest, warm, birch forest, cherry grove, flower forest, meadow, pale garden, swamp,
/// and flowerless badlands) each get a batch of grass-only cases.
const BONE_MEAL_FLOWER_BIOMES: [&str; 9] = [
    "dark_forest",
    "jungle",
    "birch_forest",
    "cherry_grove",
    "flower_forest",
    "meadow",
    "pale_garden",
    "swamp",
    "badlands",
];

/// 群系批：只在没指定维度、天气、时钟、群系和单题，`--only` 也没有或者就是草方块时加。题数没
/// 指定时每批 1000 道随机题，长花的固定题每批都跑。
///
/// The biome batches, added only without an explicit dimension, weather, clock, biome or single
/// case, and when `--only` is absent or names grass. Without `--cases` each batch draws 1000
/// random cases; the fixed flower cases always run.
fn biome_batches(options: &Options, other_dimension: bool) -> Vec<Vec<String>> {
    if !extra_batch_for(
        options,
        other_dimension,
        &["grass_block", "minecraft:grass_block", "GrassBlock"],
    ) {
        return Vec::new();
    }
    let cases = !options.forwarded.chunks(2).any(|pair| pair[0] == "--cases");
    BONE_MEAL_FLOWER_BIOMES
        .iter()
        .map(|biome| {
            let mut batch = vec![
                "--biome".to_owned(),
                (*biome).to_owned(),
                "--only".to_owned(),
                "grass_block".to_owned(),
            ];
            if cases {
                batch.extend(["--cases".to_owned(), "1000".to_owned()]);
            }
            batch
        })
        .collect()
}

fn run_batch(command: &Command, options: &Options, extra: Vec<String>) -> Result<(), String> {
    // 这一批的参数也记进重现命令（官方取同名参数的最后一个）。
    // The batch's own arguments join the rerun command too (vanilla keeps the last of a name).
    let mut options = options.clone();
    options.forwarded.extend(extra);
    let options = &options;
    let java_args = options.java_args();
    let mut child = command
        .program_and_args(&java_args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("cannot run java: {error}"))?;
    let log = collect_log(&mut child)?;
    let stdout = child.stdout.take().ok_or("java has no stdout")?;

    let mut session = Session::new(options.clone());
    capture_replay_panics();
    let read = session.read_lines(BufReader::new(stdout));
    if read.is_err() {
        // 这边不再读了，JVM 会一直等着管道。
        let _ = child.kill();
    }

    let status = child
        .wait()
        .map_err(|error| format!("cannot wait for java: {error}"))?;
    let log = log.recv().unwrap_or_default().join("\n");
    read.map_err(|error| format!("{error}\n{log}"))?;
    if !status.success() {
        return Err(format!("BlockOracle.java failed: {status}\n{log}"));
    }
    session.finish()
}

/// 用同一条命令再起一个进程，换成这批题的参数。
trait CommandArgs {
    fn program_and_args(&self, args: &[String]) -> Command;
}

impl CommandArgs for Command {
    fn program_and_args(&self, args: &[String]) -> Command {
        let mut command = Command::new(self.get_program());
        command
            .current_dir(self.get_current_dir().unwrap_or_else(|| Path::new(".")))
            .args(self.get_args())
            .args(args);
        command
    }
}

/// 官方日志在另一个线程里读，不然管道写满时 JVM 会停住。只留最后几行，JVM 失败时才看。
pub(crate) fn collect_log(child: &mut Child) -> Result<mpsc::Receiver<Vec<String>>, String> {
    let stderr = child.stderr.take().ok_or("java has no stderr")?;
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut tail = Vec::new();
        for line in BufReader::new(stderr).lines().map_while(Result::ok) {
            if tail.len() == LOG_TAIL {
                tail.remove(0);
            }
            tail.push(line);
        }
        let _ = sender.send(tail);
    });
    Ok(receiver)
}

/// 一次运行的状态。
struct Session {
    options: Options,
    cache: mc_bamboo_blocks::cache::RedstoneCache,
    names: Names,
    header: Option<Header>,
    report: Report,
    ended: bool,
}

impl Session {
    fn new(options: Options) -> Self {
        Self {
            report: Report::new(options.show, options.show_blocked),
            cache: mc_bamboo_blocks::cache::RedstoneCache::new(
                mc_bamboo_blocks::cache::CacheConfig::immediate(),
            ),
            options,
            names: Names::new(),
            header: None,
            ended: false,
        }
    }

    fn read_lines(&mut self, source: BufReader<impl Read>) -> Result<(), String> {
        for line in source.lines() {
            let line = line.map_err(|error| format!("cannot read from java: {error}"))?;
            let parsed: Line = serde_json::from_str(&line)
                .map_err(|error| format!("bad oracle line: {error}\n{line}"))?;
            self.accept(parsed)?;
        }
        Ok(())
    }

    /// 打印结果，有失败时返回错误。
    fn finish(&self) -> Result<(), String> {
        if !self.ended {
            return Err("BlockOracle.java stopped before its end line".to_owned());
        }
        if self.options.redstone_cache {
            println!(
                "redstone cache: {} triggers, {} replays, {} records, {} rejected",
                self.cache.stats().triggers,
                self.cache.stats().replays,
                self.cache.stats().recorded,
                self.cache.stats().rejected,
            );
        }
        self.report.print(&self.options.rerun_args());
        self.report.verdict()
    }

    fn accept(&mut self, line: Line) -> Result<(), String> {
        match line {
            Line::Header(header) => self.accept_header(header),
            Line::Case(case) => self.accept_case(&case),
            Line::Mine(mine) => self.accept_mine(&mine),
            Line::Skip(skip) => {
                let block = self.names.block(&skip.block)?;
                // 本来就不比较的刻里官方代码抛了异常（比如传送门随机刻在假世界里生成僵尸猪灵），
                // 照不比较算，不算假世界坏了。
                let out_of_scope = match skip.kind {
                    Kind::Tick => tick_exclusion(block),
                    Kind::Random => random_tick_exclusion(block),
                    Kind::Explode => None,
                    _ => None,
                };
                match Rule::of_skip(&skip.reason).or(out_of_scope) {
                    Some(rule) => self.report.skipped(block, skip.kind, rule),
                    None => self.report.broken_oracle(block, skip.kind, &skip.reason),
                }
                Ok(())
            }
            Line::End(end) => {
                self.ended = true;
                self.report.check_totals(end.cases, end.skipped)
            }
        }
    }

    fn accept_header(&mut self, header: Header) -> Result<(), String> {
        if header.version != version::GAME_VERSION || header.protocol != version::PROTOCOL_VERSION {
            return Err(format!(
                "the generated data is for {} (protocol {}), the official jar is {} (protocol {})",
                version::GAME_VERSION,
                version::PROTOCOL_VERSION,
                header.version,
                header.protocol
            ));
        }
        if header.max_chained_updates != MAX_CHAINED_NEIGHBOR_UPDATES {
            return Err(format!(
                "the fake world allows {} chained updates, mc-bamboo-blocks {MAX_CHAINED_NEIGHBOR_UPDATES}",
                header.max_chained_updates
            ));
        }
        if !matches!(header.weather.as_str(), "clear" | "rain" | "thunder") {
            return Err(format!("unknown oracle weather {}", header.weather));
        }
        self.report.start(&header);
        self.header = Some(header);
        Ok(())
    }

    fn accept_mine(&mut self, mine: &Mine) -> Result<(), String> {
        let block = self.names.block(&mine.block)?;
        let (tool, _) = self.names.item(&mine.tool)?;
        let mut official = mine
            .drops
            .iter()
            .map(|drop| Ok((self.names.item(&drop.item)?.0, drop.count)))
            .collect::<Result<Vec<_>, String>>()?;
        official.sort();
        match crate::entity_oracle::mined_outcome(
            mine.seed,
            mine.state,
            tool,
            &mine.tool_enchantments,
        ) {
            Ok((ours, orbs, seed, spawned))
                if ours == official
                    && orbs == mine.xp_orbs
                    && seed == mine.random_seed
                    && silverfish_count(&spawned) == silverfish_count(&mine.spawned) =>
            {
                self.report.mine_checked(block, true, "");
            }
            Ok((ours, orbs, seed, spawned)) => self.report.mine_checked(
                block,
                false,
                &format!(
                    "{}: drops official {official:?} bamboo {ours:?}, xp official {:?} bamboo {orbs:?}, spawned official {:?} bamboo {spawned:?}, random official {} bamboo {seed}",
                    mine.block, mine.xp_orbs, mine.spawned, mine.random_seed
                ),
            ),
            Err(error) => {
                self.report.mine_checked(block, false, &format!("{}: {error}", mine.block));
            }
        }
        Ok(())
    }

    fn accept_case(&mut self, case: &Case) -> Result<(), String> {
        let block = self.names.block(&case.block)?;
        let header = self.header.as_ref().ok_or("case before the header")?;
        let kind = case.action.kind;

        let exclusion = case_exclusion(case, block, &self.names)?;
        if plays_primed_tnt(case) {
            self.report.note_primed(exclusion);
        }
        if let Some(rule) = exclusion {
            self.report.excluded(block, kind, rule);
            return Ok(());
        }
        let cache = self.options.redstone_cache.then_some(&mut self.cache);
        let replayed = match run_guarded(case, header, &self.names, cache)? {
            Ok(replayed) => replayed,
            Err(message) => {
                let mismatch = Mismatch {
                    panic: Some(message),
                    ..Mismatch::default()
                };
                self.report.mismatched(block, case, None, &mismatch, &[]);
                return Ok(());
            }
        };
        let mismatch = compare(case, &replayed, &self.names, &mut self.report)?;
        if left_to_the_item(case, &replayed, &mismatch) {
            self.report.excluded(block, kind, Rule::ItemUseOn);
            return Ok(());
        }
        if mismatch.is_empty() {
            self.report.passed(block, case);
        } else {
            let blockers = blockers(case, &replayed, &self.names)?;
            self.report
                .mismatched(block, case, Some(&replayed), &mismatch, &blockers);
        }
        Ok(())
    }
}

/// 官方的方块没有吃掉这次点击，结果来自还没移植的非方块物品的 `useOn`。
/// 这时官方可以多做事（物品自己的效果），我们做不到；但我们做的每一件事官方都得做了、而且做得一样：
/// 方块多吃了点击、改了官方没改的格子、多放了官方没有的音效或等级事件，照常算失败。
/// 两边都有、而且一样的变化（比如场景里的漏斗在之后几刻搬了东西）不妨碍排除。
/// 音效和等级事件也一样：我们发的每一条官方都得有，官方多出来的可以留下。
///
/// The official block passed the click and the result came from a non-block item whose `useOn` is
/// not ported. Vanilla may do more (the item's own effect), which Bamboo cannot; but everything
/// Bamboo did must also have happened in vanilla, the same way. A block that consumed the click, a
/// cell Bamboo changed that vanilla left alone or changed differently, or a sound or level event
/// Bamboo played that vanilla did not, still counts as a failure. Changes both sides made
/// identically (say, a hopper in the scene moving items afterwards) do not prevent the exclusion.
/// The same rule covers sounds and level events: each one Bamboo emitted must be in vanilla's list.
/// Extra vanilla entries may remain.
fn left_to_the_item(case: &Case, replayed: &Replayed, mismatch: &Mismatch) -> bool {
    let changes_also_official = replayed.changes.iter().all(|(&pos, &state)| {
        case.outcome
            .changes
            .iter()
            .any(|cell| cell.pos() == pos && cell.state() == state)
    });
    case.action.item_use_on
        && case.outcome.item_reached
        && unported_item_use_on(&case.action.item_class).is_some()
        && replayed.result == "pass"
        && changes_also_official
        && covered_by(&replayed.level_events, &case.outcome.level_events)
        && covered_by(&replayed.game_events, &case.outcome.game_events)
        && covered_by(&replayed.sounds, &case.outcome.sounds)
        && (replayed.destroyed.is_empty() || !mismatch.destroyed)
        && (replayed.ticks.is_empty() || !mismatch.ticks)
        && mismatch.panic.is_none()
}

/// `done` 里的每一项都在 `official` 里出现过，用掉一次。官方可以多出来。
///
/// Every entry in `done` occurs in `official`, each one consumed once. Vanilla may have more.
fn covered_by<T: PartialEq + Clone>(done: &[T], official: &[T]) -> bool {
    let mut left = official.to_vec();
    done.iter().all(|item| {
        let Some(index) = left.iter().position(|official| official == item) else {
            return false;
        };
        left.remove(index);
        true
    })
}

/// 不用重放就知道不比较的题。
fn case_exclusion(case: &Case, block: &Block, names: &Names) -> Result<Option<Rule>, String> {
    if case.outcome.analog_content {
        return Ok(Some(Rule::AnalogInput));
    }
    if fires_a_vault_event(case) {
        return Ok(Some(Rule::BlockEntityEvent));
    }
    let rule = match case.action.kind {
        // 看目标格上的方块，不看题目类。旁边的床会把头写进题目那一格。
        // The cell at the target, not the case's class. A neighbouring bed writes its head there.
        Kind::Destroy if case.outcome.result == "refused" && !target_is_game_master(case) => {
            Some(Rule::CanDestroyBlock)
        }
        Kind::Place | Kind::Use if clicks_comparator_with_analog_input(case) => {
            Some(Rule::AnalogInput)
        }
        Kind::Tick => tick_exclusion(block),
        Kind::Random => random_tick_exclusion(block),
        Kind::Explode => None,
        _ => None,
    };
    match rule {
        Some(rule) => Ok(Some(rule)),
        None => settled_out_of_scope(case, names),
    }
}

/// 宝库的方块实体在状态切换、插钥匙和吐战利品时自己报事件、放音效。Bamboo 没有方块实体。
/// 只在官方结果里真的出现这些声音或 3015–3017 时整题排除。宝库在场但这次没触发，照常比较。
/// Exclude the case only when the official outcome actually contains those sounds or events
/// 3015-3017. A vault that did not fire is still compared.
fn fires_a_vault_event(case: &Case) -> bool {
    const SOUNDS: [&str; 6] = [
        "minecraft:block.vault.insert_item",
        "minecraft:block.vault.insert_item_fail",
        "minecraft:block.vault.reject_rewarded_player",
        "minecraft:block.vault.open_shutter",
        "minecraft:block.vault.close_shutter",
        "minecraft:block.vault.eject_item",
    ];
    const EVENTS: [i32; 3] = [3015, 3016, 3017];
    case.outcome.sounds.iter().any(|sound| {
        SOUNDS
            .iter()
            .any(|name| i32::from(mc_bamboo_data::sounds::sound_event(name)) == sound.0)
    }) || case
        .outcome
        .level_events
        .iter()
        .any(|event| EVENTS.contains(&event.0))
}

/// 这题是 `MobBucketItem.use`。倒出之后 `checkExtraContent` 会 `spawn`，再 `playAmbientSound`。
/// This case is `MobBucketItem.use`. After emptying, `checkExtraContent` spawns the mob and
/// calls `playAmbientSound`.
fn pours_a_mob_bucket(case: &Case) -> bool {
    case.action.kind == Kind::Item && case.action.item_class == "MobBucketItem"
}

/// 这一声是刚生成的生物自己叫的（`Mob.playAmbientSound`）。
///
/// The sound just-spawned mob makes through `Mob.playAmbientSound`.
///
/// `EntityType.spawn` / `MobBucketItem.spawn` 在放进世界之后只调一次 `playAmbientSound`。
/// 那一声来自 `LivingEntity.makeSound(getAmbientSound())`，再进 `Entity.playSound`：
/// `level.playSound(null, getX(), getY(), getZ(), ...)`。所以同时满足才算：
/// Both spawn paths call `playAmbientSound` once after adding the mob; it goes through
/// `LivingEntity.makeSound` and `Entity.playSound`, which passes a null `except`:
/// - `excluded == false`。桶自己的 `playEmptySound` 传入玩家，留下来照比。
///   `excluded == false`: the bucket's own `playEmptySound` passes the player and stays.
/// - 注册表名以 `minecraft:entity.<生物路径>.` 或该生物某个声音变体族的名字开头。
///   鲑鱼是 `entity.salmon.ambient`，美西螈是 `idle_water` / `idle_air`，犰狳是
///   `entity.armadillo.ambient`；26.3 起猫、鸡、牛、猪、狼按变体分声音，见
///   [`sound_variant_prefixes`]。方块发出的 `entity.generic.extinguish_fire`、
///   `entity.tnt.primed` 路径对不上，留下来照比。蝌蚪和硫磺立方的 `getAmbientSound`
///   是 null，没有这一声。
///   The name starts with `minecraft:entity.<mob path>.` or one of that mob's sound-variant
///   families. Since 26.3 cats, chickens, cows, pigs and wolves have sound variants, see
///   [`sound_variant_prefixes`]. Block sounds such as `entity.generic.extinguish_fire` and
///   `entity.tnt.primed` stay comparable; tadpoles and sulfur cubes have no ambient sound.
fn spawned_mob_sound(sound: &SoundPlay, entity: &str) -> bool {
    if sound.7 {
        return false;
    }
    let Some(path) = entity.strip_prefix("minecraft:") else {
        return false;
    };
    let Ok(index) = usize::try_from(sound.0) else {
        return false;
    };
    let Some(name) = mc_bamboo_data::sounds::SOUND_EVENTS
        .get(index)
        .map(|event| event.name)
    else {
        return false;
    };
    let Some(rest) = name.strip_prefix("minecraft:entity.") else {
        return false;
    };
    // 音效名第二段（到下一个点号前）属于这个生物：注册名本身，或它的某个声音变体族。
    // The second segment of the sound name belongs to this mob: its registry name, or one of
    // its sound-variant families.
    let belongs = |prefix: &str| {
        rest.strip_prefix(prefix)
            .is_some_and(|tail| tail.starts_with('.'))
    };
    belongs(path) || sound_variant_prefixes(path).iter().any(|p| belongs(p))
}

/// 26.3 的"声音变体"让这些生物的叫声音效分成几族：`getAmbientSound` 取自实体上的
/// 变体，音效名第二段是变体的 `soundEventIdentifier`，而不是实体注册名。比如猫刷怪蛋
/// 刷出来的猫可能叫 `entity.cat_royal.stray_ambient`，幼猫用 `entity.baby_cat.*`。这些
/// 都还是刚生成的生物自己叫的那一声（`Mob.playAmbientSound`），音高一样取自不确定的
/// 实体随机源，所以连同 `<注册名>.` 一起放宽。表里是 26.3 字节码里每个 `*SoundVariants`
/// 注册的全部变体族，只放宽这些已知族，不放松到任意前缀。
///
/// Since 26.3 these mobs have sound variants: `getAmbientSound` reads the entity's variant and
/// the sound name's second segment is the variant's `soundEventIdentifier`, not the mob's
/// registry name. A cat from a spawn egg can call `entity.cat_royal.stray_ambient`, and a baby
/// cat uses `entity.baby_cat.*`. These are still the just-spawned mob's own call
/// (`Mob.playAmbientSound`) whose pitch comes from the unseeded entity random, so they are
/// relaxed along with `<registry name>.`. The table lists every variant family each
/// `*SoundVariants` registers in the 26.3 bytecode; only these known families are relaxed.
fn sound_variant_prefixes(mob: &str) -> &'static [&'static str] {
    match mob {
        "cat" => &["cat_royal", "baby_cat"],
        "chicken" => &["chicken_picky"],
        "cow" => &["cow_moody"],
        // 哞菇是 `AbstractCow`，叫声取牛的声音变体。
        // A mooshroom is an `AbstractCow` and calls with the cow sound variants.
        "mooshroom" => &["cow", "cow_moody"],
        // 行商羊驼和洞穴蜘蛛没覆写叫声，用父类羊驼、蜘蛛的音效。
        // Trader llamas and cave spiders keep their parent llama and spider sounds.
        "trader_llama" => &["llama"],
        "cave_spider" => &["spider"],
        "pig" => &["pig_mini", "pig_big"],
        "wolf" => &[
            "wolf_puglin",
            "wolf_sad",
            "wolf_angry",
            "wolf_grumpy",
            "wolf_big",
            "wolf_cute",
        ],
        _ => &[],
    }
}

/// 刚生成的生物叫了一声时，音高之外全比。
///
/// 官方实体的随机源是 `RandomSource.create()`，种子由 `nanoTime()` 派生，每次跑都不同；
/// `getVoicePitch()` 从它取两次 `nextFloat`，所以这一声的音高不可确定。Bamboo 的实体随机源
/// 由岛的种子源播种，音高确定但和官方对不上。只放宽音高一个字段，音效名、坐标、音量、
/// 来源、是否跳过玩家都照比，保证「生成时确实叫了一声」仍然被验证。
///
/// Vanilla seeds each entity's random with `nanoTime()` via `RandomSource.create()`, and
/// `getVoicePitch()` draws two floats from it, so this pitch differs on every run. Bamboo
/// seeds entity randoms from the island's seed source. Only the pitch is relaxed: the sound,
/// position, volume, source and excluded flag still have to match, which keeps the check
/// that the mob really did call out on spawn.
///
/// 狼的 `pant` / `ambient` 两个名字见 [`same_spawn_sound_name`]。
///
/// A wolf's `pant` / `ambient` names: see [`same_spawn_sound_name`].
fn spawned_sound_matches(official: &SoundPlay, ours: &SoundPlay, entity: &str) -> bool {
    same_spawn_sound_name(official.0, ours.0, entity)
        && official.1 == ours.1
        && official.2 == ours.2
        && official.3 == ours.3
        && official.4 == ours.4
        && official.5 == ours.5
        && official.7 == ours.7
}

/// 这只桶生成的生物。不是生物桶时是 `None`。
/// The mob this bucket spawns, or `None` when this is not a mob bucket.
fn mob_bucket_entity<'a>(case: &Case, names: &'a Names) -> Option<&'a str> {
    let from_hand = pours_a_mob_bucket(case).then(|| case.action.used_item());
    let from_dispenser = dispenser_positions(case).iter().find_map(|&pos| {
        const MOB_BUCKETS: &[&str] = &[
            "minecraft:salmon_bucket",
            "minecraft:cod_bucket",
            "minecraft:pufferfish_bucket",
            "minecraft:tropical_fish_bucket",
            "minecraft:axolotl_bucket",
            "minecraft:tadpole_bucket",
            "minecraft:sulfur_cube_bucket",
        ];
        MOB_BUCKETS
            .iter()
            .copied()
            .find(|item| dispenser_lost(case, pos, item))
    });
    let name = from_hand.or(from_dispenser)?;
    names
        .item(name)
        .ok()
        .and_then(|(_, item)| item.bucket_entity)
}

/// 这题刚生成的生物：生物桶取物品上的 `type`，刷怪蛋取物品名去掉 `_spawn_egg`。
/// `itemReached` 为假时方块吃掉了点击，官方没有生成生物，也就不放宽任何音高。
/// 发射器打出的刷怪蛋也算（[`dispensed_egg_mob`]），和手里用的一样照常比较。
///
/// The mob this case spawns: the bucket's `type` component, or the spawn-egg item name.
/// With `itemReached` false the block consumed the click and nothing spawned. A
/// dispenser-fired spawn egg counts too ([`dispensed_egg_mob`]) and is compared like a
/// held one.
fn spawned_mob_entity(case: &Case, names: &Names) -> Option<String> {
    if let Some(entity) = mob_bucket_entity(case, names) {
        return Some(entity.to_owned());
    }
    if case.action.item_class == "SpawnEggItem" && case.outcome.item_reached {
        return case
            .action
            .used_item()
            .strip_suffix("_spawn_egg")
            .map(str::to_owned);
    }
    dispensed_egg_mob(case)
}

/// 发射器打出的刷怪蛋生成的生物：离开发射器的那种刷怪蛋，物品名去掉 `_spawn_egg`。
///
/// The mob a dispenser-fired spawn egg spawned: the egg that left the dispenser, named
/// by its item minus `_spawn_egg`.
fn dispensed_egg_mob(case: &Case) -> Option<String> {
    dispenser_positions(case).iter().find_map(|&pos| {
        case.contents.iter().find_map(|stack| {
            (stack.pos() == pos && dispenser_lost(case, pos, stack.item()))
                .then(|| stack.item().strip_suffix("_spawn_egg").map(str::to_owned))
                .flatten()
        })
    })
}

/// 有刚生成的生物时，那一声只放宽音高，其余声音照常逐条全比；两边条数也必须一样
/// （Bamboo 现在同样收集这一声，不再从官方列表里删掉）。
///
/// When a mob was just spawned, only that sound's pitch is relaxed; every other sound is
/// compared field by field, and both lists must have the same length (Bamboo now collects
/// the spawn sound too, instead of dropping it from the official list).
fn sounds_match(case: &Case, names: &Names, official: &[SoundPlay], ours: &[SoundPlay]) -> bool {
    let Some(entity) = spawned_mob_entity(case, names) else {
        return official == ours;
    };
    spawn_sounds_match(&entity, official, ours)
}

/// 生成了 `entity` 这只生物的题里，两边的声音列表算不算一样。
///
/// Whether the two sound lists match in a case that spawned `entity`.
///
/// 刚放出来的蝙蝠是倒挂的，`Bat.getAmbientSound` 用实体随机源决定叫不叫，两边先去掉这一声。
/// A fresh bat is resting and `Bat.getAmbientSound` decides with the entity random whether to
/// call, so that call is dropped from both sides first.
fn spawn_sounds_match(entity: &str, official: &[SoundPlay], ours: &[SoundPlay]) -> bool {
    let keep = |sound: &&SoundPlay| entity != "minecraft:bat" || !spawned_mob_sound(sound, entity);
    let official: Vec<&SoundPlay> = official.iter().filter(keep).collect();
    let ours: Vec<&SoundPlay> = ours.iter().filter(keep).collect();
    official.len() == ours.len()
        && official.iter().zip(&ours).all(|(a, b)| {
            if spawned_mob_sound(a, entity) && spawned_mob_sound(b, entity) {
                spawned_sound_matches(a, b, entity)
            } else {
                a == b
            }
        })
}

/// 狼的 `getAmbientSound`：没生气时三次里一次是 `pant`（驯服又残血是 `whine`），其余是
/// `ambient`，取的是实体随机源。同一个声音变体族里这两个名字互相算对。
///
/// A wolf's `getAmbientSound`: when not angry, one time in three it pants (or whines when tame
/// and hurt), otherwise it calls `ambient`, using the entity random. Within one sound-variant
/// family those two names match each other.
fn same_spawn_sound_name(official: i32, ours: i32, entity: &str) -> bool {
    if official == ours {
        return true;
    }
    if entity != "minecraft:wolf" {
        return false;
    }
    let name = |id: i32| {
        usize::try_from(id)
            .ok()
            .and_then(|index| mc_bamboo_data::sounds::SOUND_EVENTS.get(index))
            .map(|event| event.name)
    };
    let (Some(a), Some(b)) = (name(official), name(ours)) else {
        return false;
    };
    let family_and_call = |name: &'static str| {
        let (family, call) = name.rsplit_once('.')?;
        matches!(call, "ambient" | "pant").then_some(family)
    };
    matches!((family_and_call(a), family_and_call(b)), (Some(x), Some(y)) if x == y)
}

/// 目标格上的方块是 `GameMasterBlock`。
///
/// The block on the target cell is a `GameMasterBlock`.
///
/// 创造模式里剑的 `canDestroyBlock` 对任何方块都是假，调用方进 `destroy_block` 之前就停了。
/// 那种拒绝只在目标格真是这个类时才比较：Bamboo 自己会拒绝。旁边的床会把头写进拼图方块那一格，
/// 目标就不再是 `GameMasterBlock`，拒绝来自物品，整题排除。
/// In creative a sword's `canDestroyBlock` is false for every block, so the caller stops before
/// `destroy_block`. That refusal is compared only when the cell really is this class: Bamboo
/// refuses it itself. A bed beside a jigsaw writes its head onto that cell, so the target is no
/// longer a `GameMasterBlock`. The refusal comes from the item, and the case is excluded.
fn target_is_game_master(case: &Case) -> bool {
    scene_state(case, case.action.target()).is_a(BlockAncestor::GameMasterBlock)
}

/// 题目开始时这一格的状态。
fn scene_state(case: &Case, pos: BlockPos) -> BlockState {
    let cell = case.scene.iter().find(|cell| cell.pos() == pos);
    BlockState(cell.map_or(blocks::AIR, |cell| cell.state()))
}

/// 点中的比较器会重新读输入。内容已经建模的容器两边读到的一样，可以比较；
/// 讲台这类还没保留内容的方块实体，这题只能排除。
fn clicks_comparator_with_analog_input(case: &Case) -> bool {
    let state_at = |pos: BlockPos| scene_state(case, pos);
    let pos = case.action.target();
    let clicked = state_at(pos);
    if block_id_of_state(clicked.0) != block_id_of_state(blocks::COMPARATOR) {
        return false;
    }
    let facing = clicked.get(HORIZONTAL_FACING);
    let input_pos = pos.relative(facing);
    let input = state_at(input_pos);
    let behind = state_at(input_pos.relative(facing));
    let modeled = |state: BlockState| is_modeled_container(state);
    if modeled(input) || input.is_redstone_conductor() && modeled(behind) {
        return false;
    }
    input.has_analog_output_signal()
        || input.is_redstone_conductor() && behind.has_analog_output_signal()
}

/// 内容已经在重放里建模的容器方块。末影箱的槽位在玩家身上，不算。
fn is_modeled_container(state: BlockState) -> bool {
    state.class().ancestors().iter().any(|ancestor| {
        matches!(
            ancestor,
            BlockAncestor::ChestBlock
                | BlockAncestor::BarrelBlock
                | BlockAncestor::ShulkerBoxBlock
                | BlockAncestor::HopperBlock
                | BlockAncestor::DispenserBlock
                | BlockAncestor::JukeboxBlock
                | BlockAncestor::DecoratedPotBlock
                | BlockAncestor::ChiseledBookShelfBlock
                | BlockAncestor::CrafterBlock
                | BlockAncestor::AbstractFurnaceBlock
                | BlockAncestor::BrewingStandBlock
                | BlockAncestor::ShelfBlock
        )
    })
}

/// 状态 ID 不在注册表里时返回 `None`：这题照常交给重放，panic 在那边算一道失败。
/// 排除判断比重放先跑，不能自己碰不合法的 ID。
fn state_of(id: u32) -> Option<BlockState> {
    block_id_of_state(id).map(|_| BlockState(id))
}

/// 动作和 settle 走完之后这一格的状态：`changes` 里记录的是和场景不同的格子。
fn final_state(case: &Case, pos: BlockPos) -> Option<BlockState> {
    let cell = case
        .outcome
        .changes
        .iter()
        .find(|cell| cell.pos() == pos)
        .or_else(|| case.scene.iter().find(|cell| cell.pos() == pos));
    match cell {
        Some(cell) => state_of(cell.state()),
        None => Some(BlockState::AIR),
    }
}

/// 非默认的发射事件：烟花、火焰弹、风弹。
///
/// Non-default projectile dispense events: fireworks, fire charges, wind charges.
const SPECIAL_PROJECTILE_EVENTS: [i32; 3] = [1004, 1018, 1051];
const NORMAL_PROJECTILE_EVENT: i32 = 1002;

/// 这一格是发射器，不是投掷器。
///
/// This cell is a dispenser, not a dropper.
fn is_dispenser_at(case: &Case, pos: BlockPos) -> bool {
    // 排除判断比重放先跑。不合法的状态 ID 留给重放里的 panic，这里当成不是发射器。
    //
    // Exclusion runs before the replay. An illegal state id is left for that panic
    // and is not treated as a dispenser here.
    known_scene_state(case, pos).is_some_and(|state| {
        state.is_a(BlockAncestor::DispenserBlock) && !state.is_a(BlockAncestor::DropperBlock)
    })
}

/// 场景里这一格的状态。ID 不在注册表里时是 `None`。
///
/// The scene state at this cell. `None` when the id is not in the registry.
fn known_scene_state(case: &Case, pos: BlockPos) -> Option<BlockState> {
    let id = case
        .scene
        .iter()
        .find(|cell| cell.pos() == pos)
        .map_or(blocks::AIR, |cell| cell.state());
    state_of(id)
}

/// 上面有漏斗。数量变少可能是漏斗吸走的，不是发射器自己发出去的。
///
/// A hopper sits above. A smaller count may be the hopper pulling, not the dispenser firing.
fn hopper_above(case: &Case, pos: BlockPos) -> bool {
    final_state(case, pos.above()).is_some_and(|state| state.is_a(BlockAncestor::HopperBlock))
        || known_scene_state(case, pos.above())
            .is_some_and(|state| state.is_a(BlockAncestor::HopperBlock))
}

fn stack_count(stacks: &[ContainerStack], pos: BlockPos, item: &str) -> i32 {
    stacks
        .iter()
        .filter(|stack| stack.pos() == pos && stack.item() == item)
        .map(|stack| stack.count())
        .sum()
}

/// 这个发射器里某种物品变少了，而且上面没有漏斗。
///
/// This item got smaller in the dispenser, and no hopper sits above it.
fn dispenser_lost(case: &Case, pos: BlockPos, item: &str) -> bool {
    is_dispenser_at(case, pos)
        && !hopper_above(case, pos)
        && stack_count(&case.contents, pos, item) > stack_count(&case.outcome.contents, pos, item)
}

fn dispenser_positions(case: &Case) -> Vec<BlockPos> {
    let mut positions = Vec::new();
    for cell in &case.scene {
        if is_dispenser_at(case, cell.pos()) && !positions.contains(&cell.pos()) {
            positions.push(cell.pos());
        }
    }
    positions
}

/// 官方放了 `entity.tnt.primed`。
///
/// Official played `entity.tnt.primed`.
fn plays_primed_tnt(case: &Case) -> bool {
    case.outcome
        .sounds
        .iter()
        .any(|sound| sound_name(sound.0) == Some("minecraft:entity.tnt.primed"))
}

/// 这一格的发射器发过 1000、1001、1002 或非默认的发射事件，或者它的物品变少了。
///
/// This dispenser played 1000, 1001, 1002 or a non-default dispense event, or its items got
/// smaller.
fn dispenser_shot_at(case: &Case, pos: BlockPos) -> bool {
    let event = case.outcome.level_events.iter().any(|event| {
        (matches!(event.0, 1000 | 1001 | NORMAL_PROJECTILE_EVENT)
            || SPECIAL_PROJECTILE_EVENTS.contains(&event.0))
            && BlockPos::new(event.1, event.2, event.3) == pos
    });
    event || total_at(case, pos) > total_after(case, pos)
}

fn total_at(case: &Case, pos: BlockPos) -> i32 {
    case.contents
        .iter()
        .filter(|stack| stack.pos() == pos)
        .map(|stack| stack.count())
        .sum()
}

fn total_after(case: &Case, pos: BlockPos) -> i32 {
    case.outcome
        .contents
        .iter()
        .filter(|stack| stack.pos() == pos)
        .map(|stack| stack.count())
        .sum()
}

fn sound_name(id: i32) -> Option<&'static str> {
    let index = usize::try_from(id).ok()?;
    mc_bamboo_data::sounds::SOUND_EVENTS
        .get(index)
        .map(|event| event.name)
}

/// 这题的世界随机源要和官方对上：主角是发射器，而且它真的动过。
///
/// This case compares `level.random`: the subject is a dispenser, and it actually fired.
fn compares_dispenser_seed(case: &Case) -> bool {
    // 只比这题的主角就是发射器的情况。场景里顺便被带动的发射器不拿来比种子，
    // 旁边的门一类方块可能多取用不上的随机数。
    //
    // Only cases whose subject is the dispenser compare seeds. A dispenser that
    // fired as a side effect does not. A door beside it may draw unused random.
    case.block == "minecraft:dispenser"
        && dispenser_positions(case)
            .iter()
            .any(|&pos| dispenser_shot_at(case, pos))
}

/// `settle` 里跑过不在范围里的计划刻：官方的世界已经被它改过，这道题比不了。
fn settled_out_of_scope(case: &Case, names: &Names) -> Result<Option<Rule>, String> {
    for name in &case.outcome.ran {
        if let Some(rule) = tick_exclusion(names.block(name)?) {
            return Ok(Some(rule));
        }
    }
    Ok(None)
}

/// 外层的错误是题目本身有问题，内层的错误是 `mc-bamboo-blocks` 的 panic。
fn run_guarded(
    case: &Case,
    header: &Header,
    names: &Names,
    mut cache: Option<&mut mc_bamboo_blocks::cache::RedstoneCache>,
) -> Result<Result<Replayed, String>, String> {
    REPLAYING.set(true);
    let replayed = panic::catch_unwind(AssertUnwindSafe(|| {
        replay(case, header, names, cache.as_deref_mut())
    }));
    REPLAYING.set(false);
    match replayed {
        Ok(result) => result.map(Ok),
        Err(_) => Ok(Err(LAST_PANIC.take())),
    }
}

/// 这题跑过合成器的计划刻。合成器吐到空气时会从世界随机源取 7 个 double；
/// 它和 `compares_dispenser_seed` 一起决定哪些题逐位比较最后的种子。别的题里官方还会
/// 为没有移植的实体、声音和粒子取数，那是已经记录在 README 里的已知差异。
///
/// Whether this case ran a crafter's scheduled tick. A crafter ejecting into air draws seven
/// doubles from the world random. Together with `compares_dispenser_seed` this decides which
/// cases compare the final seed bit for bit. In other cases vanilla also draws for unported
/// entities, sounds and particles, which is a known difference documented in README.
fn crafter_tick_ran(case: &Case) -> bool {
    case.action.kind == Kind::Tick && case.block == "minecraft:crafter"
        || case.outcome.ran.iter().any(|id| id == "minecraft:crafter")
}

/// 放世界生成地物的方块：树苗、红树胎生苗、杜鹃、蘑菇、菌、草方块、苔藓块和菌岩。
///
/// Blocks that place world-generation features: saplings, mangrove propagules, azaleas,
/// mushrooms, fungi, grass, moss and nylium.
const FEATURE_GROWERS: [BlockClass; 8] = [
    BlockClass::SaplingBlock,
    BlockClass::MangrovePropaguleBlock,
    BlockClass::AzaleaBlock,
    BlockClass::MushroomBlock,
    BlockClass::NetherFungusBlock,
    BlockClass::GrassBlock,
    BlockClass::BonemealableFeaturePlacerBlock,
    BlockClass::NyliumBlock,
];

/// 这题的主角会当场放地物（骨粉或随机刻），逐位比较 `level.random` 最后的种子：
/// 树、巨型蘑菇取多少个数都在里面，少取一个都会发现。
///
/// The subject places a feature on the spot (bone meal or a random tick), so the final
/// `level.random` seed is compared bit for bit: every draw of the tree or huge mushroom
/// is in it, and one missing draw shows.
fn grows_a_feature(case: &Case, names: &Names) -> Result<bool, String> {
    let grower = FEATURE_GROWERS.contains(&names.block(&case.block)?.class);
    Ok(grower
        && match case.action.kind {
            Kind::Use => case.action.item_class == "BoneMealItem",
            Kind::Random | Kind::Chunk => true,
            _ => false,
        })
}

/// 比较一道题，`Mismatch::is_empty` 表示一致。
fn compare(
    case: &Case,
    replayed: &Replayed,
    names: &Names,
    report: &mut Report,
) -> Result<Mismatch, String> {
    let answer = &case.outcome;
    let official = comparable_ticks(&answer.ticks, names, report)?;
    let ours = in_scope_scheduled(&replayed.ticks, names)?;
    if let Some(entity) = spawned_mob_entity(case, names) {
        let pitched = answer
            .sounds
            .iter()
            .zip(&replayed.sounds)
            .filter(|(a, b)| spawned_mob_sound(a, &entity) && spawned_mob_sound(b, &entity))
            .count();
        report.note_mob_sounds(pitched as u64);
    }
    Ok(Mismatch {
        result: answer.result != replayed.result,
        cells: differing_cells(case, replayed),
        destroyed: answer.destroyed != replayed.destroyed,
        level_events: answer.level_events != replayed.level_events,
        game_events: answer.game_events != replayed.game_events,
        sounds: !sounds_match(case, names, &answer.sounds, &replayed.sounds),
        contents: answer.contents != replayed.contents,
        ticks: !same_queues(&official, &ours),
        compared_ticks: (official, ours),
        gained: answer.gained != replayed.gained,
        random: (answer.hatchlings.is_some()
            || compares_dispenser_seed(case)
            || crafter_tick_ran(case)
            || grows_a_feature(case, names)?)
            && answer
                .random_seed
                .is_some_and(|seed| seed != replayed.random_seed),
        spawned: infested_spawns(&answer.spawned) != infested_spawns(&replayed.spawned)
            || answer.hatchlings != replayed.hatchlings,
        panic: None,
    })
}

/// 只比较虫蚀方块刷出来的蠹虫：官方 `spawned` 里还有 Bamboo 没建模的实体
/// （例如硫磺立方），那些和方块行为无关，不能因为它们判失败。
///
/// Compare only the silverfish spawned by infested blocks. Vanilla's `spawned`
/// list also contains entities Bamboo does not model (e.g. sulfur cubes); those
/// are unrelated to the block behaviour and must not fail the case.
fn infested_spawns(spawned: &[String]) -> usize {
    silverfish_count(spawned)
}

/// 经验球在 Java 侧进 `spawned`，Bamboo 只算数值不建实体；挖掘题同样只比蠹虫。
///
/// Experience orbs appear in Java's `spawned` while Bamboo only computes their
/// values; mining cases also compare silverfish only.
fn silverfish_count(spawned: &[String]) -> usize {
    spawned
        .iter()
        .filter(|name| name.as_str() == "minecraft:silverfish")
        .count()
}

/// 方块和流体是两条队列，各自比较。
fn same_queues(official: &[Scheduled], ours: &[Scheduled]) -> bool {
    let queue = |ticks: &[Scheduled], fluid: bool| -> Vec<Scheduled> {
        ticks
            .iter()
            .filter(|tick| tick.fluid == fluid)
            .cloned()
            .collect()
    };
    [false, true]
        .into_iter()
        .all(|fluid| same_ticks(&queue(official, fluid), &queue(ours, fluid)))
}

/// 两边结束时状态不同的格子。
fn differing_cells(case: &Case, replayed: &Replayed) -> BTreeSet<BlockPos> {
    let official: BTreeMap<BlockPos, u32> = case
        .outcome
        .changes
        .iter()
        .map(|cell| (cell.pos(), cell.state()))
        .collect();
    let same = |pos: &BlockPos| official.get(pos) == replayed.changes.get(pos);
    official
        .keys()
        .chain(replayed.changes.keys())
        .filter(|pos| !same(pos))
        .copied()
        .collect()
}

/// 官方的计划刻里要比较的部分，每条队列按执行顺序排好。不比较的条目计入排除表。
fn comparable_ticks(
    ticks: &[Tick],
    names: &Names,
    report: &mut Report,
) -> Result<Vec<Scheduled>, String> {
    let mut comparable = Vec::with_capacity(ticks.len());
    for tick in ticks {
        let id = if tick.is_fluid() {
            fluid_name(tick.id())?
        } else {
            let block = names.block(tick.id())?;
            if let Some(rule) = tick_exclusion(block) {
                report.excluded_entry(rule);
                continue;
            }
            block.name
        };
        if tick.delay() == Tick::RANDOM_DELAY {
            report.excluded_entry(Rule::RandomDelay);
        }
        comparable.push(Scheduled {
            pos: tick.pos(),
            fluid: tick.is_fluid(),
            id,
            delay: tick.delay(),
            priority: tick.priority(),
        });
    }
    comparable.sort_by_key(|tick| (tick.fluid, tick.delay, tick.priority));
    Ok(comparable)
}

/// 官方的流体名，也就是 [`FLUID_NAMES`] 里的那一个。
fn fluid_name(name: &str) -> Result<&'static str, String> {
    FLUID_NAMES
        .iter()
        .find(|&&known| known == name)
        .copied()
        .ok_or_else(|| format!("unknown fluid {name}, are the generated files stale?"))
}

fn in_scope_scheduled(ticks: &[Scheduled], names: &Names) -> Result<Vec<Scheduled>, String> {
    let mut comparable = Vec::with_capacity(ticks.len());
    for tick in ticks {
        if tick.fluid || tick_exclusion(names.block(tick.id)?).is_none() {
            comparable.push(tick.clone());
        }
    }
    Ok(comparable)
}

/// 官方的列表按执行顺序写，所以没有随机延迟时逐项比较。
/// 有随机延迟时执行顺序定不下来，只比较集合。
fn same_ticks(official: &[Scheduled], ours: &[Scheduled]) -> bool {
    if official.len() != ours.len() {
        return false;
    }
    if official.iter().all(|tick| tick.delay != Tick::RANDOM_DELAY) {
        return official == ours;
    }
    let mut remaining: Vec<&Scheduled> = ours.iter().collect();
    official.iter().all(|tick| {
        let found = remaining.iter().position(|candidate| {
            candidate.pos == tick.pos
                && candidate.id == tick.id
                && candidate.priority == tick.priority
                && (tick.delay == Tick::RANDOM_DELAY || candidate.delay == tick.delay)
        });
        found.map(|index| remaining.swap_remove(index)).is_some()
    })
}

/// 这道题碰过的、还没移植的类。手上方块物品放的方块不一定进了世界，也算碰过。
fn blockers(case: &Case, replayed: &Replayed, names: &Names) -> Result<Vec<BlockClass>, String> {
    let (_, held) = names.item(case.action.used_item())?;
    let held_blocks = [held.block, held.wall_block].into_iter().flatten();
    let mut classes: Vec<BlockClass> = replayed
        .touched
        .iter()
        .map(|&id| blocks::BLOCKS[id].class)
        .chain(held_blocks.map(|id| blocks::BLOCKS[id as usize].class))
        .filter(|&class| !is_ported(class))
        .collect();
    classes.sort_by_key(|class| format!("{class:?}"));
    classes.dedup();
    Ok(classes)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::state::HAS_RECORD;

    use super::*;
    use mc_bamboo_data::sounds;

    fn scheduled(x: i32, delay: i32) -> Scheduled {
        Scheduled {
            pos: BlockPos::new(x, 64, 0),
            fluid: false,
            id: "minecraft:sugar_cane",
            delay,
            priority: 0,
        }
    }

    fn fluid_tick(x: i32, delay: i32) -> Scheduled {
        Scheduled {
            fluid: true,
            id: "minecraft:water",
            ..scheduled(x, delay)
        }
    }

    const HEADER: &str = r#"{"type":"header","version":"26.3","protocol":777,"seed":1,"cases":1,
        "maxChainedUpdates":1000000,"gameTime":100000,"minY":-64,"maxY":319}"#;
    const END: &str = r#"{"type":"end","cases":1,"skipped":0}"#;

    /// 在 (0, 64, 0) 的石头顶面放一块石头，`scene` 和 `outcome` 由测试给。
    fn place_stone(scene: &str, outcome: &str) -> String {
        click_top("minecraft:stone", "BlockItem", scene, outcome)
    }

    /// 主手拿着 `item` 点 (0, 64, 0) 的顶面。
    fn click_top(item: &str, class: &str, scene: &str, outcome: &str) -> String {
        let use_on = class != "BlockItem";
        let action = format!(
            r#"{{"kind":"use","main":"{item}","off":"minecraft:air","hand":"main",
            "itemClass":"{class}","itemUseOn":{use_on},"pos":[0,64,0],"face":"up",
            "loc":["3fe0000000000000","4050400000000000","3fe0000000000000"],"inside":false,
            "actor":["4014000000000000","4050400000000000","4014000000000000"],
            "yaw":"00000000","pitch":"00000000","sneak":false,
            "box":["4012666666666666","4050400000000000","4012666666666666",
                   "4015999999999999","4050c00000000000","4015999999999999"],"others":[],"settle":0}}"#
        )
        .replace('\n', " ");
        format!(
            r#"{{"type":"case","id":0,"seed":31,"block":"minecraft:stone","class":"Block","scene":{scene},"action":{action},"outcome":{outcome}}}"#
        )
    }

    fn answer(result: &str, changes: &str) -> String {
        answer_with_ticks(result, changes, "[]")
    }

    fn answer_with_ticks(result: &str, changes: &str, ticks: &str) -> String {
        answer_with_sounds_and_ticks(result, changes, "[]", ticks)
    }

    fn answer_with_sounds_and_ticks(
        result: &str,
        changes: &str,
        sounds: &str,
        ticks: &str,
    ) -> String {
        answer_with_events(result, changes, sounds, ticks, "[]")
    }

    fn answer_with_events(
        result: &str,
        changes: &str,
        sounds: &str,
        ticks: &str,
        game_events: &str,
    ) -> String {
        format!(
            r#"{{"result":"{result}","changes":{changes},"destroyed":[],"gameEvents":{game_events},"sounds":{sounds},"ticks":{ticks},"ran":[],"analogContent":false,"itemReached":true,"spawned":[],"rng":false}}"#
        )
    }

    /// 一条官方 `gameEvent` 的 JSON：注册名、来源（1 是玩家）、受影响状态（没有时 -1）、
    /// 位置，浮点写成位的十六进制。
    ///
    /// One vanilla `gameEvent` as JSON: name, source (1 is the player), affected state (-1
    /// when absent) and position, with the doubles written as hex bits.
    fn game_event(name: &str, source: u8, state: i64, x: f64, y: f64, z: f64) -> String {
        format!(
            "[\"{name}\",{source},{state},\"{:016x}\",\"{:016x}\",\"{:016x}\"]",
            x.to_bits(),
            y.to_bits(),
            z.to_bits(),
        )
    }

    /// 一条官方 `playSeededSound` 的 JSON，浮点写成位的十六进制。
    fn sound(
        id: &str,
        x: f64,
        y: f64,
        z: f64,
        source: mc_bamboo_data::sounds::SoundSource,
        volume: f32,
        pitch: f32,
    ) -> String {
        format!(
            "[{},\"{:016x}\",\"{:016x}\",\"{:016x}\",{},\"{:08x}\",\"{:08x}\",true]",
            mc_bamboo_data::sounds::sound_event(id),
            x.to_bits(),
            y.to_bits(),
            z.to_bits(),
            source.id(),
            volume.to_bits(),
            pitch.to_bits(),
        )
    }

    /// `ran` 是 `settle` 里跑过计划刻的方块，用逗号隔开的带引号的 ID。
    fn answer_after_ticks(result: &str, changes: &str, ran: &str) -> String {
        format!(
            r#"{{"result":"{result}","changes":{changes},"destroyed":[],"ticks":[],"ran":[{ran}],"analogContent":false,"itemReached":true,"spawned":[],"rng":false}}"#
        )
    }

    fn verdict_of(case: &str) -> Result<(), String> {
        let header = HEADER.replace('\n', " ");
        let text = format!("{header}\n{case}\n{END}\n");
        let mut session = Session::new(Options::parse(&[]).expect("合法"));
        session
            .read_lines(BufReader::new(text.as_bytes()))
            .expect("这些行符合格式");
        session.report.verdict()
    }

    #[test]
    fn the_official_answer_passes() {
        let stone = blocks::STONE;
        let place = sound(
            "minecraft:block.stone.place",
            0.5,
            65.5,
            0.5,
            sounds::BLOCKS,
            1.0,
            0.8,
        );
        // `BlockItem.place`：`BLOCK_PLACE` 来自玩家，受影响状态是放下的石头，在格子中心。
        // `BlockItem.place`: `BLOCK_PLACE` from the player with the placed stone, at the centre.
        let placed = game_event("minecraft:block_place", 1, i64::from(stone), 0.5, 65.5, 0.5);
        let case = place_stone(
            &format!("[[0,64,0,{stone}]]"),
            &answer_with_events(
                "success",
                &format!("[[0,65,0,{stone}]]"),
                &format!("[{place}]"),
                "[]",
                &format!("[{placed}]"),
            ),
        );
        assert_eq!(verdict_of(&case), Ok(()));
        // 少了这条游戏事件就算不一致。
        // Without that game event the case differs.
        let silent = place_stone(
            &format!("[[0,64,0,{stone}]]"),
            &answer_with_sounds_and_ticks(
                "success",
                &format!("[[0,65,0,{stone}]]"),
                &format!("[{place}]"),
                "[]",
            ),
        );
        assert!(verdict_of(&silent).is_err());
    }

    #[test]
    fn a_different_result_or_world_fails() {
        let stone = blocks::STONE;
        let scene = format!("[[0,64,0,{stone}]]");
        let wrong_result = place_stone(&scene, &answer("fail", &format!("[[0,65,0,{stone}]]")));
        assert!(verdict_of(&wrong_result).is_err());
        let wrong_world = place_stone(&scene, &answer("success", "[]"));
        assert!(verdict_of(&wrong_world).is_err());
    }

    #[test]
    fn a_case_that_settled_an_out_of_scope_tick_is_not_compared() {
        let stone = blocks::STONE;
        let scene = format!("[[0,64,0,{stone}]]");
        // 官方的命令方块在 settle 里跑了计划刻，我们不跑，这一题只能排除。
        // 沙子以前也走这条排除，下落已经做了，不再用它当例子。
        //
        // A command block that ticked during settle is still out of scope, so the case is excluded.
        // Sand used to take this path; falling is implemented, so it is no longer the example.
        let command = answer_after_ticks("success", "[]", r#""minecraft:command_block""#);
        assert_eq!(verdict_of(&place_stone(&scene, &command)), Ok(()));
        let lamp = answer_after_ticks("success", "[]", r#""minecraft:redstone_lamp""#);
        assert!(verdict_of(&place_stone(&scene, &lamp)).is_err());
    }

    #[test]
    fn a_case_that_read_unsupported_container_contents_is_not_compared() {
        let stone = blocks::STONE;
        let scene = format!("[[0,64,0,{stone}]]");
        // 官方标记了 analogContent：比较器读到了还没建模的容器内容。
        let read =
            answer("fail", "[]").replace("\"analogContent\":false", "\"analogContent\":true");
        assert_eq!(verdict_of(&place_stone(&scene, &read)), Ok(()));
        // 同一道题不标记时照常比较，结果是错的就失败。
        assert!(verdict_of(&place_stone(&scene, &answer("fail", "[]"))).is_err());
    }

    #[test]
    fn a_ported_item_use_on_is_compared() {
        let scene = format!("[[0,64,0,{}]]", blocks::STONE);
        let fire = format!("[[0,65,0,{}]]", blocks::FIRE);
        let flint = "minecraft:flint_and_steel";
        // 点着的火在自己身上排了下一个刻，延迟来自世界随机源，写成官方的“随机延迟”。
        let fire_tick = r#"[[0,65,0,"block","minecraft:fire",-1,0]]"#;
        // 声音在点火之前，音高是世界随机源的第一个 `nextFloat`。
        let pitch = mc_bamboo_blocks::LevelRandom::new(31).source().next_float() * 0.4 + 0.8;
        let use_sound = sound(
            "minecraft:item.flintandsteel.use",
            0.5,
            65.5,
            0.5,
            sounds::BLOCKS,
            1.0,
            pitch,
        );
        // `FlintAndSteelItem.useOn` 点火：`BLOCK_PLACE` 来自玩家、没有受影响状态，官方传的是
        // 点中的石头而不是火的位置。
        // `FlintAndSteelItem.useOn` lighting fire: `BLOCK_PLACE` from the player with no
        // affected state, at the clicked stone rather than the fire, as vanilla passes it.
        let placed = game_event("minecraft:block_place", 1, -1, 0.5, 64.5, 0.5);
        let lit = click_top(
            flint,
            "FlintAndSteelItem",
            &scene,
            &answer_with_events(
                "success",
                &fire,
                &format!("[{use_sound}]"),
                fire_tick,
                &format!("[{placed}]"),
            ),
        );
        assert_eq!(verdict_of(&lit), Ok(()));
        let left_alone = click_top(flint, "FlintAndSteelItem", &scene, &answer("pass", "[]"));
        assert!(verdict_of(&left_alone).is_err());
    }

    #[test]
    fn an_unported_item_use_on_is_not_compared() {
        let scene = format!("[[0,64,0,{}]]", blocks::STONE);
        let hung = format!("[[0,64,1,{}]]", blocks::STONE);
        // 拴绳点在石头上：Bamboo 返回 Pass，排除表允许官方的 Success 被跳过。
        // 末影水晶点在石头上会返回 Fail，矿车和画等已经建模的物品也不适合当这个例子。
        // A lead used on stone: Bamboo returns Pass, and the exclusion lets the
        // official Success pass. An end crystal on stone returns Fail, and modelled
        // items like minecarts and paintings no longer fit this test either.
        let case = click_top(
            "minecraft:lead",
            "LeadItem",
            &scene,
            &answer("success", &hung),
        );
        assert_eq!(verdict_of(&case), Ok(()));
        assert!(unported_item_use_on("BoneMealItem").is_none());
    }

    #[test]
    fn a_comparator_reading_an_analog_output_is_not_compared() {
        let scene = format!(
            "[[0,64,0,{}],[0,64,-1,{}]]",
            blocks::COMPARATOR,
            blocks::LECTERN
        );
        let case = place_stone(&scene, &answer("fail", "[]"));
        assert_eq!(verdict_of(&case), Ok(()));
    }

    #[test]
    fn a_comparator_reading_a_scene_jukebox_is_compared() {
        let record = BlockState(blocks::JUKEBOX).with(HAS_RECORD, true);
        let scene = format!("[[0,64,0,{}],[0,64,-1,{}]]", blocks::COMPARATOR, record.0);
        // 假世界补的是 `music_disc_13`，比较器读到 1。错的答案不再被整题跳过。
        //
        // The fake world fills `music_disc_13` and the comparator reads 1. A wrong answer is
        // no longer skipped for the whole case.
        let case = place_stone(&scene, &answer("fail", "[]"));
        assert!(verdict_of(&case).is_err());
    }

    #[test]
    fn a_panic_fails_the_case_and_the_run_goes_on() {
        // 不存在的状态 ID：读到这一格时 mc-bamboo-blocks 会 panic。
        let case = place_stone("[[0,64,0,4000000]]", &answer("success", "[]"));
        let error = verdict_of(&case).expect_err("panic 算失败");
        assert!(error.contains("1 failures"), "{error}");
    }

    #[test]
    fn a_stream_without_its_end_line_is_an_error() {
        let mut session = Session::new(Options::parse(&[]).expect("合法"));
        let header = HEADER.replace('\n', " ");
        session
            .read_lines(BufReader::new(header.as_bytes()))
            .expect("这一行符合格式");
        assert!(session.finish().is_err());
    }

    #[test]
    fn a_bad_line_stops_the_reading() {
        let mut session = Session::new(Options::parse(&[]).expect("合法"));
        assert!(
            session
                .read_lines(BufReader::new("not json\n".as_bytes()))
                .is_err()
        );
    }

    #[test]
    fn options_split_into_forwarded_and_local() {
        let options =
            Options::parse(&["--seed", "2", "--show", "5", "--only", "SlabBlock"]).expect("合法");
        assert_eq!(options.forwarded, ["--seed", "2", "--only", "SlabBlock"]);
        assert_eq!(options.show, 5);
        assert!(!options.show_blocked);
        let java_args = options.java_args();
        assert_eq!(java_args[..4], options.forwarded);
        assert_eq!(java_args[4], "--untick");
        assert!(java_args[5].split(',').any(|class| class == "CommandBlock"));
        assert!(!java_args[5].split(',').any(|class| class == "FallingBlock"));
        assert_eq!(java_args[6], "--unrandom");
        assert_eq!(java_args[7], "NetherPortalBlock");
        assert!(
            !java_args[7]
                .split(',')
                .any(|class| class == "TurtleEggBlock")
        );
        assert_eq!(options.rerun_args(), "--only SlabBlock");
        assert!(Options::parse(&["--seed"]).is_err());
        assert!(Options::parse(&["--show", "many"]).is_err());
        assert!(Options::parse(&["--nonsense"]).is_err());
    }

    #[test]
    fn turtle_egg_batch_respects_explicit_clocks_and_filters() {
        let batch = |args: &[&str]| turtle_egg_batch(&Options::parse(args).unwrap(), false);
        assert_eq!(
            batch(&[]).unwrap(),
            [
                "--clock-ticks",
                "21500",
                "--only",
                "turtle_egg",
                "--cases",
                "1000"
            ]
        );
        assert!(batch(&["--only", "TurtleEggBlock"]).is_some());
        assert!(batch(&["--only", "grass_block"]).is_none());
        assert!(batch(&["--clock-ticks", "6000"]).is_none());
        assert!(batch(&["--case", "1"]).is_none());
        assert!(turtle_egg_batch(&Options::parse(&[]).unwrap(), true).is_none());
    }

    /// 群系批只在默认全量和只出草方块时加，带上群系、草方块和缺省 1000 题。
    ///
    /// Biome batches join only the default full run and grass-only runs.
    #[test]
    fn biome_batches_follow_the_grass_filter() {
        let plain = Options::parse(&[]).expect("合法");
        let batches = biome_batches(&plain, false);
        assert_eq!(batches.len(), BONE_MEAL_FLOWER_BIOMES.len());
        assert_eq!(
            batches[0],
            [
                "--biome",
                "dark_forest",
                "--only",
                "grass_block",
                "--cases",
                "1000"
            ]
        );
        let grass = Options::parse(&["--only", "grass_block", "--cases", "50"]).expect("合法");
        assert_eq!(biome_batches(&grass, false)[0].len(), 4);
        for args in [
            &["--only", "SlabBlock"][..],
            &["--weather", "rain"],
            &["--biome", "swamp"],
            &["--case", "3"],
        ] {
            let options = Options::parse(args).expect("合法");
            assert!(biome_batches(&options, false).is_empty(), "{args:?}");
        }
        assert!(biome_batches(&plain, true).is_empty());
        let biome = Options::parse(&["--biome", "swamp"]).expect("合法");
        assert_eq!(biome.rerun_args(), "--biome swamp");
    }

    #[test]
    fn pure_runs_avoid_what_is_not_ported() {
        let options = Options::parse(&["--pure", "--cases", "10"]).expect("合法");
        let args = options.java_args();
        assert_eq!(args[2], "--avoid");
        assert!(!args[3].split(',').any(|class| class == "SlabBlock"));
        assert_eq!(options.rerun_args(), "--pure");
    }

    #[test]
    fn every_rule_says_why() {
        for rule in Rule::ALL {
            assert!(!rule.name().is_empty());
            assert!(
                rule.reason().contains(':'),
                "{} 的原因要说明范围",
                rule.name()
            );
        }
    }

    #[test]
    fn skip_reasons_map_to_rules_but_exceptions_do_not() {
        assert_eq!(
            Rule::of_skip("random-entity:Player.eat"),
            Some(Rule::EntityRandom)
        );
        // 世界的随机源和官方逐位相同，不再有这种排除。
        assert_eq!(Rule::of_skip("random:KelpBlock.getStateForPlacement"), None);
        assert_eq!(Rule::of_skip("explosion:x"), Some(Rule::Explosion));
        assert_eq!(Rule::of_skip("untick:FallingBlock"), None);
        assert_eq!(
            Rule::of_skip("untick:CommandBlock"),
            Some(Rule::CommandTick)
        );
        assert_eq!(Rule::of_skip("untick:StairBlock"), None);
        assert_eq!(Rule::of_skip("unrandom:TurtleEggBlock"), None);
        assert_eq!(
            Rule::of_skip("unrandom:NetherPortalBlock"),
            Some(Rule::EntityRandomTick)
        );
        assert_eq!(Rule::of_skip("exception:NullPointerException"), None);
    }

    /// 一条官方 `playSeededSound`，每个字段都能单独改。
    fn play(
        name: &str,
        x: f64,
        volume: f32,
        pitch: f32,
        source: sounds::SoundSource,
        excluded: bool,
    ) -> lines::SoundPlay {
        lines::SoundPlay(
            i32::from(sounds::sound_event(name)),
            lines::Double(x),
            lines::Double(64.0),
            lines::Double(0.0),
            source.id(),
            lines::Float(volume),
            lines::Float(pitch),
            excluded,
        )
    }

    #[test]
    fn only_the_spawned_mobs_own_sound_is_recognised() {
        let ambient = play(
            "minecraft:entity.armadillo.ambient",
            0.0,
            1.0,
            1.0,
            sounds::NEUTRAL,
            false,
        );
        let salmon = play(
            "minecraft:entity.salmon.ambient",
            0.0,
            1.0,
            1.0,
            sounds::NEUTRAL,
            false,
        );
        let bucket = play(
            "minecraft:item.bucket.empty_fish",
            0.0,
            1.0,
            1.0,
            sounds::NEUTRAL,
            true,
        );
        let primed = play(
            "minecraft:entity.tnt.primed",
            0.0,
            1.0,
            1.0,
            sounds::BLOCKS,
            false,
        );
        let extinguish = play(
            "minecraft:entity.generic.extinguish_fire",
            0.0,
            1.0,
            1.0,
            sounds::BLOCKS,
            false,
        );
        let skipped_entity = play(
            "minecraft:entity.armadillo.ambient",
            0.0,
            1.0,
            1.0,
            sounds::NEUTRAL,
            true,
        );
        assert!(spawned_mob_sound(&ambient, "minecraft:armadillo"));
        assert!(!spawned_mob_sound(&ambient, "minecraft:chicken"));
        assert!(spawned_mob_sound(
            &play(
                "minecraft:entity.axolotl.idle_water",
                0.0,
                1.0,
                1.0,
                sounds::NEUTRAL,
                false
            ),
            "minecraft:axolotl"
        ));
        assert!(spawned_mob_sound(&salmon, "minecraft:salmon"));
        assert!(!spawned_mob_sound(&bucket, "minecraft:salmon"));
        assert!(!spawned_mob_sound(&primed, "minecraft:salmon"));
        assert!(!spawned_mob_sound(&extinguish, "minecraft:salmon"));
        assert!(!spawned_mob_sound(&skipped_entity, "minecraft:armadillo"));
    }

    /// 哞菇、行商羊驼、洞穴蜘蛛的叫声借用牛、羊驼、蜘蛛的音效名，音高同样来自不确定的
    /// 实体随机源。
    ///
    /// Mooshrooms, trader llamas and cave spiders use cow, llama and spider sound names; their
    /// pitch also comes from the unseeded entity random.
    #[test]
    fn borrowed_sound_names_count_as_the_spawned_mobs_own_sound() {
        let sound = |name: &str| play(name, 0.0, 1.0, 1.0, sounds::NEUTRAL, false);
        for (entity, name) in [
            ("minecraft:mooshroom", "minecraft:entity.cow.ambient"),
            ("minecraft:mooshroom", "minecraft:entity.cow_moody.ambient"),
            ("minecraft:trader_llama", "minecraft:entity.llama.ambient"),
            ("minecraft:cave_spider", "minecraft:entity.spider.ambient"),
        ] {
            assert!(spawned_mob_sound(&sound(name), entity), "{entity} {name}");
        }
        assert!(!spawned_mob_sound(
            &sound("minecraft:entity.cow.ambient"),
            "minecraft:trader_llama"
        ));
    }

    /// 狼的 `getAmbientSound` 用实体随机源三选一：`pant` 或 `ambient`。同一族里这两个名字
    /// 互相算对；换了族、或者换成别的声音照样不对。
    ///
    /// A wolf's `getAmbientSound` picks `pant` or `ambient` with the entity random. Within one
    /// family the two names match each other; another family or another sound still differs.
    #[test]
    fn a_spawned_wolf_may_pant_or_call() {
        let sound = |name: &str, pitch: f32| play(name, 0.0, 0.4, pitch, sounds::NEUTRAL, false);
        let call = sound("minecraft:entity.wolf_angry.ambient", 0.8);
        let pant = sound("minecraft:entity.wolf_angry.pant", 1.0);
        let other = sound("minecraft:entity.wolf_big.pant", 1.0);
        let growl = sound("minecraft:entity.wolf_angry.growl", 1.0);
        let wolf = "minecraft:wolf";
        assert!(spawn_sounds_match(wolf, &[call], &[pant]));
        assert!(spawn_sounds_match(wolf, &[pant], &[call]));
        assert!(!spawn_sounds_match(wolf, &[call], &[other]));
        assert!(!spawn_sounds_match(wolf, &[call], &[growl]));
        assert!(!spawn_sounds_match("minecraft:cow", &[call], &[pant]));
    }

    /// 刚放出来的蝙蝠是倒挂的，`getAmbientSound` 四次里三次是 null，取的是实体随机源：
    /// 有没有这一声两边都可能不同，别的声音照比。
    ///
    /// A fresh bat is resting, so `getAmbientSound` is null three times in four with the entity
    /// random: either side may or may not have the call. Other sounds are still compared.
    #[test]
    fn a_spawned_bat_may_stay_quiet() {
        let call = play(
            "minecraft:entity.bat.ambient",
            0.0,
            0.1,
            0.98,
            sounds::NEUTRAL,
            false,
        );
        let click = play(
            "minecraft:block.wooden_button.click_on",
            0.0,
            0.3,
            0.6,
            sounds::BLOCKS,
            false,
        );
        let bat = "minecraft:bat";
        assert!(spawn_sounds_match(bat, &[call], &[]));
        assert!(spawn_sounds_match(bat, &[], &[call]));
        assert!(spawn_sounds_match(bat, &[click, call], &[click]));
        assert!(!spawn_sounds_match(bat, &[click], &[]));
        assert!(!spawn_sounds_match("minecraft:cow", &[call], &[]));
    }

    #[test]
    fn sound_variant_families_count_as_the_spawned_mobs_own_sound() {
        let sound = |name: &str| play(name, 0.0, 1.0, 1.0, sounds::NEUTRAL, false);
        // 26.3 字节码里每种 *SoundVariants 注册的全部变体族。
        // Every variant family each *SoundVariants registers in the 26.3 bytecode.
        for (mob, families) in [
            ("cat", &["cat_royal", "baby_cat"][..]),
            ("chicken", &["chicken_picky"][..]),
            ("cow", &["cow_moody"][..]),
            ("pig", &["pig_mini", "pig_big"][..]),
            (
                "wolf",
                &[
                    "wolf_puglin",
                    "wolf_sad",
                    "wolf_angry",
                    "wolf_grumpy",
                    "wolf_big",
                    "wolf_cute",
                ][..],
            ),
        ] {
            let entity = format!("minecraft:{mob}");
            // 注册名本身照旧认。
            assert!(
                spawned_mob_sound(&sound(&format!("minecraft:entity.{mob}.ambient")), &entity),
                "{mob} 自己的 ambient 应该认"
            );
            for family in families {
                assert!(
                    spawned_mob_sound(
                        &sound(&format!("minecraft:entity.{family}.ambient")),
                        &entity
                    ),
                    "{family} 应该是 {mob} 的变体族"
                );
            }
        }
        // 猫的变体音效不能被别的生物认领，也不能把方块音效放宽。
        let royal = sound("minecraft:entity.cat_royal.stray_ambient");
        assert!(spawned_mob_sound(&royal, "minecraft:cat"));
        assert!(!spawned_mob_sound(&royal, "minecraft:wolf"));
        assert!(!spawned_mob_sound(&royal, "minecraft:chicken"));
        let skipped = play(
            "minecraft:entity.cat_royal.stray_ambient",
            0.0,
            1.0,
            1.0,
            sounds::NEUTRAL,
            true,
        );
        assert!(!spawned_mob_sound(&skipped, "minecraft:cat"));
        assert!(!spawned_mob_sound(
            &sound("minecraft:entity.generic.extinguish_fire"),
            "minecraft:cat"
        ));
    }

    #[test]
    fn a_variant_family_sound_still_ignores_only_the_pitch() {
        let name = "minecraft:entity.cat_royal.stray_ambient";
        let first = play(name, -22.5, 1.0, 0.937, sounds::NEUTRAL, false);
        let other_pitch = play(name, -22.5, 1.0, 1.138, sounds::NEUTRAL, false);
        assert!(spawned_sound_matches(
            &first,
            &other_pitch,
            "minecraft:armadillo"
        ));
        let other_position = play(name, -21.5, 1.0, 0.937, sounds::NEUTRAL, false);
        assert!(!spawned_sound_matches(
            &first,
            &other_position,
            "minecraft:armadillo"
        ));
    }

    #[test]
    fn a_spawned_mobs_sound_ignores_only_the_pitch() {
        let entity = "minecraft:armadillo";
        let first = play(
            "minecraft:entity.armadillo.ambient",
            8.5,
            1.0,
            1.046,
            sounds::NEUTRAL,
            false,
        );
        // 同名同坐标，只有音高不同：官方实体的随机源没播种，这一项比不了。
        let other_pitch = play(
            "minecraft:entity.armadillo.ambient",
            8.5,
            1.0,
            0.913,
            sounds::NEUTRAL,
            false,
        );
        assert!(spawned_sound_matches(
            &first,
            &other_pitch,
            "minecraft:armadillo"
        ));
        for different in [
            play(
                "minecraft:entity.chicken.ambient",
                8.5,
                1.0,
                1.046,
                sounds::NEUTRAL,
                false,
            ),
            play(
                "minecraft:entity.armadillo.ambient",
                9.5,
                1.0,
                1.046,
                sounds::NEUTRAL,
                false,
            ),
            play(
                "minecraft:entity.armadillo.ambient",
                8.5,
                0.4,
                1.046,
                sounds::NEUTRAL,
                false,
            ),
            play(
                "minecraft:entity.armadillo.ambient",
                8.5,
                1.0,
                1.046,
                sounds::HOSTILE,
                false,
            ),
            play(
                "minecraft:entity.armadillo.ambient",
                8.5,
                1.0,
                1.046,
                sounds::NEUTRAL,
                true,
            ),
        ] {
            assert!(
                !spawned_sound_matches(&first, &different, "minecraft:armadillo"),
                "音高之外有一项不同就必须算不一致"
            );
        }
        assert!(spawned_mob_sound(&first, entity));
    }

    #[test]
    fn spawn_egg_and_bucket_cases_find_their_spawned_mob() {
        let names = Names::new();
        let egg = click_top(
            "minecraft:armadillo_spawn_egg",
            "SpawnEggItem",
            "[[0,64,0,1]]",
            &answer("success", "[]"),
        );
        let egg_case = match serde_json::from_str::<Line>(&egg).expect("题面能解析") {
            Line::Case(case) => case,
            _ => panic!("这是一道题"),
        };
        assert_eq!(
            spawned_mob_entity(&egg_case, &names).as_deref(),
            Some("minecraft:armadillo")
        );
        // 方块吃掉点击时官方没有生成生物，不能放宽音高。
        let refused = click_top(
            "minecraft:armadillo_spawn_egg",
            "SpawnEggItem",
            "[[0,64,0,1]]",
            &answer("success", "[]").replace("\"itemReached\":true", "\"itemReached\":false"),
        );
        let refused_case = match serde_json::from_str::<Line>(&refused).expect("题面能解析") {
            Line::Case(case) => case,
            _ => panic!("这是一道题"),
        };
        assert_eq!(spawned_mob_entity(&refused_case, &names), None);
        // 不是刷怪蛋也不是生物桶时没有放宽的实体。
        let stone = click_top(
            "minecraft:stone",
            "BlockItem",
            "[[0,64,0,1]]",
            &answer("success", "[]"),
        );
        let stone_case = match serde_json::from_str::<Line>(&stone).expect("题面能解析") {
            Line::Case(case) => case,
            _ => panic!("这是一道题"),
        };
        assert_eq!(spawned_mob_entity(&stone_case, &names), None);
    }

    #[test]
    fn other_sounds_still_compare_their_pitch() {
        let names = Names::new();
        let scene = "[[0,64,0,1]]";
        let wheel = play(
            "minecraft:item.bucket.empty_fish",
            0.5,
            1.0,
            1.0,
            sounds::NEUTRAL,
            true,
        );
        // `MobBucketItem.use` 是 item 题，不是方块上的 use。
        let bucket_case = click_top(
            "minecraft:salmon_bucket",
            "MobBucketItem",
            scene,
            &answer("success", "[]"),
        )
        .replace(r#""kind":"use""#, r#""kind":"item""#);
        let bucket_case = match serde_json::from_str::<Line>(&bucket_case).expect("题面能解析")
        {
            Line::Case(case) => case,
            _ => panic!("这是一道题"),
        };
        let entity = spawned_mob_entity(&bucket_case, &names).expect("鲑鱼桶生成鲑鱼");
        assert_eq!(entity, "minecraft:salmon");
        let ours = [wheel];
        // 桶自己的倒水声不是生物叫声，音高必须一样。
        let wrong_pitch = play(
            "minecraft:item.bucket.empty_fish",
            0.5,
            1.0,
            0.75,
            sounds::NEUTRAL,
            true,
        );
        assert!(sounds_match(&bucket_case, &names, &ours, &ours));
        assert!(!sounds_match(&bucket_case, &names, &ours, &[wrong_pitch]));
    }

    #[test]
    fn block_and_fluid_queues_are_compared_separately() {
        let official = [scheduled(1, 5), fluid_tick(2, 5)];
        assert!(same_queues(&official, &[fluid_tick(2, 5), scheduled(1, 5)]));
        assert!(!same_queues(&official, &[scheduled(1, 5)]));
        assert!(!same_queues(
            &official,
            &[scheduled(1, 5), fluid_tick(2, 30)]
        ));
    }

    #[test]
    fn liquids_tick_inside_the_comparison() {
        let water = mc_bamboo_data::block_of_state(blocks::WATER).expect("水存在");
        assert_eq!(tick_exclusion(water), None);
        assert_eq!(
            fluid_name("minecraft:flowing_lava"),
            Ok("minecraft:flowing_lava")
        );
        assert!(fluid_name("minecraft:honey").is_err());
    }

    #[test]
    fn out_of_scope_ticks_cover_subclasses() {
        let sand = mc_bamboo_data::block_of_state(blocks::SAND).expect("沙子存在");
        assert_eq!(tick_exclusion(sand), None);
        let chain = mc_bamboo_data::block_of_state(blocks::CHAIN_COMMAND_BLOCK).expect("存在");
        assert_eq!(tick_exclusion(chain), Some(Rule::CommandTick));
        let repeater = mc_bamboo_data::block_of_state(blocks::REPEATER).expect("中继器存在");
        assert_eq!(tick_exclusion(repeater), None);
        let cane = mc_bamboo_data::block_of_state(blocks::SUGAR_CANE).expect("甘蔗存在");
        assert_eq!(tick_exclusion(cane), None);
    }

    #[test]
    fn ticks_compare_in_order_when_every_delay_is_known() {
        let first = [scheduled(1, 1), scheduled(2, 1)];
        let swapped = [scheduled(2, 1), scheduled(1, 1)];
        assert!(same_ticks(&first, &first));
        assert!(!same_ticks(&first, &swapped));
        assert!(!same_ticks(&first, &first[..1]));
    }

    #[test]
    fn random_delays_only_compare_position_and_type() {
        let official = [scheduled(1, Tick::RANDOM_DELAY), scheduled(2, 5)];
        assert!(same_ticks(&official, &[scheduled(2, 5), scheduled(1, 80)]));
        assert!(!same_ticks(&official, &[scheduled(2, 6), scheduled(1, 80)]));
        assert!(!same_ticks(&official, &[scheduled(3, 5), scheduled(1, 80)]));
    }
}
