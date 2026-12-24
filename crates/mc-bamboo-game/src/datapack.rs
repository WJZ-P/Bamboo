//! 数据包在游戏里的那一半：一代数据（[`DataGeneration`]）、后台加载、刻首换代、函数阶段。
//!
//! 设计见 `docs/datapack-design.md`。发现包、读文件、编译函数都在后台线程做，世界线程只
//! 在刻首收结果、换一次指针。
//!
//! The game half of data packs: one generation of data ([`DataGeneration`]), background
//! loading, the swap at the start of a tick, and the function phase.
//!
//! See `docs/datapack-design.md`. Discovering packs, reading files and compiling
//! functions happen on a background thread; the world thread only receives the result at
//! the start of a tick and swaps one pointer.

pub(crate) mod advancements;
pub(crate) mod exec;
mod fuel_numbers;
pub(crate) mod library;
pub(crate) mod network;
mod recipes;
mod reloadable_tags;
pub(crate) mod schedule;
mod table_overrides;
mod tag_overrides;
#[cfg(test)]
mod tests;
pub(crate) mod trace;
pub(crate) mod world_registries;

use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    sync::{
        Arc,
        mpsc::{Receiver, TryRecvError},
    },
    time::{Duration, Instant},
};

use mc_bamboo_data::tag_snapshot::TagSnapshot;
use mc_bamboo_datapack::{PackConfig, Repository, ResourceManager, Sources};
use mc_bamboo_protocol::text::Component;
use tracing::{info, warn};

use crate::{
    command::{console, feedback},
    global::Global,
    global_port::GlobalPort,
    region::Region,
};

use self::{
    exec::{Bound, Callback},
    library::{Function, FunctionLibrary},
};

/// 一次加载的全部结果。建好以后不再改，换代就是换这个 `Arc`。
///
/// Everything one load produces. It never changes once built; swapping generations is
/// swapping this `Arc`.
pub(crate) struct DataGeneration {
    /// 命令读未加载区块的存档位置。 / Save directory for commands reading unloaded columns.
    pub(crate) world_root: Option<PathBuf>,
    #[cfg(any(test, feature = "oracle-samples"))]
    pub(crate) server_tags: reloadable_tags::ReloadableTags,
    /// 每换一代加一。
    ///
    /// Incremented with every generation.
    pub id: u64,
    pub functions: FunctionLibrary,
    /// 本世界这一代按名可见的标签。
    /// Named tags visible in this world generation.
    pub tag_snapshot: Arc<TagSnapshot>,
    pub tag_frames: Arc<network::NetworkTags>,
    /// 打开世界时冻结的启动表；全部沿用核心表时没有。换代不重读，各代共享同一份。
    /// The startup registries frozen when the world opened, absent when all are core. Reloads do not
    /// reread them; every generation shares the same copy.
    pub(crate) world: Option<Arc<world_registries::WorldData>>,
    /// 没有接入的启动表里包改动的定义，开世界时列一次。这些表沿用核心定义；其中会改变
    /// 世界生成的在 [`PackState::open_world`] 里拦下。
    ///
    /// Definitions packs changed in startup registries without a consumer, listed once when the
    /// world opens. Those tables keep core definitions; [`PackState::open_world`] stops the ones
    /// that would alter world generation.
    pub(crate) startup_changes: Arc<[world_registries::Change]>,
    pub(crate) generation: Option<Arc<crate::worldgen::GenerationContext>>,
    /// 打开世界时冻结的村民交易和交易集；全部沿用核心时没有。各代共享同一份。
    /// The villager trades and trade sets frozen when the world opened, absent when all are core.
    /// Every generation shares the same copy.
    pub(crate) trades: Option<Arc<world_registries::FrozenTrades>>,
    pub(crate) advancements: advancements::AdvancementSource,
    pub(crate) recipe_source: mc_bamboo_recipes::RecipeSource,
    pub(super) recipes: Option<Arc<recipes::LoadedRecipes>>,
    /// 这一代随线程绑定的那部分：数字标签集，和开世界时冻结的启动表视图（各代共享同一份）。
    /// 给这个世界干活的线程在入口绑它（[`DataGeneration::bind`]），这一代不再有人拿着、
    /// 也没有线程绑着时随它一起释放。
    ///
    /// The part of this generation bound to threads: the numeric tag set and the view of the
    /// startup registries frozen when the world opened (shared by every generation). A thread
    /// working for this world binds it at its entry ([`DataGeneration::bind`]), and it is freed
    /// with the generation once nobody holds it and no thread binds it.
    pub(crate) bound: mc_bamboo_data::WorldData,
    /// 这一代的战利品族：战利品表、谓词、物品修饰器、上下文数字提供器、槽位来源，连同按
    /// 这一代标签解析出来的缓存。没有包动它们、标签也是内置的时，是进程共用的那一份。
    ///
    /// The loot family of this generation: loot tables, predicates, item modifiers, context
    /// number providers and slot sources, with the cache parsed against this generation's
    /// tags. The value the process shares when no pack touches them and the tags are the
    /// built-in ones.
    pub(crate) loot: Arc<mc_bamboo_loot::LootData>,
    pub(crate) numbers: Option<Arc<fuel_numbers::LootFuelNumbers>>,
}

impl DataGeneration {
    /// 在当前线程上按这一代解析命令和战利品结构：`#标签`、谓词 / 修饰器 / 提供器的名字都
    /// 看这一代。
    ///
    /// Parse commands and loot structures against this generation on the current thread:
    /// `#tags` and predicate / modifier / provider names resolve here.
    pub(crate) fn with_parser<T>(&self, f: impl FnOnce() -> T) -> T {
        self.loot.scope(|| self.tag_snapshot.with_parser(f))
    }

    /// 把这一代的标签和启动表绑到当前线程，直到守卫析构。
    ///
    /// Bind this generation's tags and startup registries to the current thread until the
    /// guard is dropped.
    pub(crate) fn bind(&self) -> mc_bamboo_data::world_data::Bound {
        self.bound.bind()
    }

    /// 这一代有没有数据包动过数字标签。
    ///
    /// Whether a data pack changed the numeric tags of this generation.
    pub(crate) fn tags_overridden(&self) -> bool {
        !Arc::ptr_eq(&self.bound.tags, mc_bamboo_data::TagSet::built_in())
    }
}

impl DataGeneration {
    /// 本世界的 `test_instance` / `test_environment` 两张表（开世界时冻结，换代沿用）。
    ///
    /// This world's `test_instance` / `test_environment` tables (frozen when the world opened,
    /// kept across reloads).
    pub(crate) fn game_tests(&self) -> &Arc<crate::gametest::registry::Registry> {
        self.world
            .as_ref()
            .and_then(|world| world.game_tests.as_ref())
            .unwrap_or_else(|| crate::gametest::registry::Registry::core())
    }
}

impl Default for DataGeneration {
    fn default() -> Self {
        Self {
            world_root: None,
            #[cfg(any(test, feature = "oracle-samples"))]
            server_tags: Default::default(),
            id: 0,
            functions: FunctionLibrary::default(),
            tag_snapshot: Arc::default(),
            tag_frames: network::NetworkTags::core(),
            world: None,
            startup_changes: Arc::from([]),
            generation: None,
            trades: None,
            advancements: Default::default(),
            recipe_source: Default::default(),
            recipes: None,
            bound: mc_bamboo_data::WorldData::built_in(),
            loot: Arc::clone(mc_bamboo_loot::LootData::built_in()),
            numbers: None,
        }
    }
}

/// 主控发给岛的一批到期计划事件。
///
/// One batch of due scheduled events the master hands to an island.
#[derive(Clone)]
pub(crate) struct DueBatch {
    /// 批次号，合岛时去重用。
    ///
    /// The batch number, to drop duplicates when islands merge.
    pub(crate) seq: u64,
    pub(crate) functions: Arc<[Arc<Function>]>,
}

/// 官方 `function-permission-level` 的缺省值（`LevelBasedPermissionSet.GAMEMASTER`）。
///
/// The default of official `function-permission-level`
/// (`LevelBasedPermissionSet.GAMEMASTER`).
pub(crate) const DEFAULT_FUNCTION_PERMISSION: u8 = mc_bamboo_command::permission::GAMEMASTERS;

/// 后台加载交回来的东西。
///
/// What a background load hands back.
struct Loaded {
    discovery: u64,
    templates: crate::structure_template::Index,
    scan_sequence: u64,
    repository: Repository,
    selected: Vec<String>,
    data: DataGeneration,
}

struct Pending {
    receiver: Receiver<std::io::Result<Loaded>>,
    /// 加载失败时接收 `commands.reload.failure` 的命令来源。
    ///
    /// The command source that receives `commands.reload.failure` if loading fails.
    source: Bound,
    /// 加载线程；没起来时是 `None`。 / The loading thread, `None` when it failed to start.
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Pending {
    /// 加载线程做完了（或者根本没起来）：下一次 [`PackState::poll`] 一定有结果。
    ///
    /// The loading thread is done (or never started), so the next [`PackState::poll`] has a
    /// result.
    fn is_done(&self) -> bool {
        let worker = self.worker.as_ref();
        worker.is_none_or(std::thread::JoinHandle::is_finished)
    }
}

/// 数据包的可变状态，放在 `Global` 里，只有主控动。
///
/// The mutable data pack state. It lives in `Global` and only the master touches it.
pub(crate) struct PackState {
    pub(crate) templates: Arc<crate::structure_template::Templates>,
    pub repository: Repository,
    plugins: Option<mc_bamboo_plugin::HookTable>,
    committed_config: PackConfig,
    pub data: Arc<DataGeneration>,
    /// 官方 `ServerFunctionManager.postReload`：换代后第一刻要跑 `#minecraft:load`。
    ///
    /// Official `ServerFunctionManager.postReload`: the first tick after a swap runs
    /// `#minecraft:load`.
    pub post_reload: bool,
    pub function_permission: u8,
    /// 装了插件时的整棵命令树，函数按它编译。
    /// The whole command tree when plugins are installed; functions are compiled with it.
    pub commands: Option<Arc<crate::command::Commands>>,
    pub schedule: schedule::TimerQueue,
    /// 这个世界「现在这一代」的单元格：换代时发布，后台线程和连接任务每干一件活绑一次。
    ///
    /// The cell of this world's "current generation": published on every swap, bound once
    /// per piece of work by background threads and connection tasks.
    pub(crate) shared: Arc<mc_bamboo_data::world_data::Shared>,
    /// 换代改了标签：`World` 要给所有在线玩家重发 `update_tags`（官方
    /// `PlayerList.reloadResources`），发完清掉。
    ///
    /// A swap changed the tags: `World` must resend `update_tags` to every player online
    /// (official `PlayerList.reloadResources`) and then clears this.
    pub tags_changed: bool,
    pub(crate) connections: Option<crate::inbound::ConfigurationTags>,
    pending: Option<Pending>,
    /// `/datapack enable|disable` 要求的、还没换进来的选中表。连着敲两条时第二条要在
    /// 第一条的结果上改（官方是同步的，天然如此）。
    ///
    /// The selection `/datapack enable|disable` asked for that has not been swapped in
    /// yet. A second command must build on the first one's result (the official code is
    /// synchronous, so it does by nature).
    target: Option<Vec<String>>,
    /// 加载期间又来了一次重载：这一次跑完再来一次。
    ///
    /// Another reload was requested while one was running: run once more afterwards.
    queued: Option<(Selection, Bound)>,
}

/// 一次重载选哪些包。
///
/// Which packs a reload selects.
pub(crate) enum Selection {
    /// `/datapack enable|disable` 给出的完整顺序。
    ///
    /// The full order given by `/datapack enable|disable`.
    Explicit(Vec<String>),
    /// `/reload`：当前选中的，加上新出现且不在禁用表里的（官方
    /// `ReloadCommand.discoverNewPacks`）。发现要读盘，所以在后台线程做。
    ///
    /// `/reload`: the current selection plus new packs that are not disabled (official
    /// `ReloadCommand.discoverNewPacks`). Discovery reads the disk, so it happens on the
    /// background thread.
    Discover,
}

impl Default for PackState {
    fn default() -> Self {
        let mut repository = Repository::new(None);
        repository.configure(&PackConfig::default());
        Self {
            templates: Arc::default(),
            committed_config: repository.config(),
            plugins: None,
            repository,
            data: Arc::new(DataGeneration::default()),
            post_reload: true,
            function_permission: DEFAULT_FUNCTION_PERMISSION,
            commands: None,
            schedule: schedule::TimerQueue::default(),
            shared: Arc::default(),
            tags_changed: false,
            connections: None,
            pending: None,
            target: None,
            queued: None,
        }
    }
}

/// 把 `selected` 里的包加载成一代数据。纯函数，可以在任何线程跑。
///
/// Load the packs in `selected` into one generation. Pure, so it runs on any thread.
fn load(
    repository: &Repository,
    selected: &[String],
    sources: &Sources,
    compiler: &library::Compiler,
    id: u64,
    previous: Option<&DataGeneration>,
    generated: Option<&std::path::Path>,
) -> std::io::Result<(DataGeneration, crate::structure_template::Index)> {
    let packs = selected.iter().filter_map(|pack| repository.pack(pack));
    let resources = ResourceManager::new(packs, sources, mc_bamboo_data::PACK_FILES)?;
    // 官方 `WorldLoader.load` 先冻结世界表再建可重载资源；`/reload` 沿用开世界时的那一份。
    // Official `WorldLoader.load` freezes the world registries before the reloadable resources, and
    // `/reload` keeps the copy from when the world opened.
    let (world, startup_changes, trades, generation) = match previous {
        Some(last) => (
            last.world.clone(),
            Arc::clone(&last.startup_changes),
            last.trades.clone(),
            last.generation.clone(),
        ),
        None => {
            let loaded = world_registries::load(&resources)?;
            (
                loaded.world.map(Arc::new),
                Arc::from(loaded.unsupported),
                loaded.trades,
                loaded.generation,
            )
        }
    };
    // 包改过附魔的世界：附魔台和铁砧的定义表挂在这一代的标签上，所以这样的世界总有自己的
    // 一份标签，不和别的世界共用内置的那份。
    // A world whose packs changed enchantments: the enchanting table and anvil definitions hang
    // off this generation's tags, so such a world always has its own tag set and never shares the
    // built-in one with other worlds.
    let enchantments = world.as_deref().and_then(|world| {
        let table = world
            .tables
            .keyed
            .iter()
            .find(|table| table.registry == mc_bamboo_data::keyed::ENCHANTMENT)?;
        match &table.data {
            mc_bamboo_data::keyed::KeyedData::Enchantments(table) => Some(Arc::clone(table)),
            _ => None,
        }
    });
    let tag_snapshot = Arc::new(tag_overrides::build(
        &resources,
        previous.map(|p| p.tag_snapshot.as_ref()),
        world.as_deref().map(|world| &world.tables),
    )?);
    // 数字标签集归这一代：和上一代内容相同就沿用同一份，没有包动标签就是进程共用的内置
    // 那一份。启动表的视图开世界时冻结一次，各代共享。
    // The numeric tag set belongs to this generation: the previous one's when the content is
    // the same, the built-in one shared by the process when no pack touches a tag. The view of
    // the startup registries is frozen once when the world opens and shared by every generation.
    let tags = match previous.filter(|last| last.tag_snapshot == tag_snapshot) {
        Some(last) => Arc::clone(&last.bound.tags),
        None => match tag_snapshot.numeric_slots() {
            Some(table) => Arc::new(
                mc_bamboo_data::TagSet::from_table(table)
                    .map_err(std::io::Error::other)?
                    .with_structures(&tag_snapshot),
            ),
            None if enchantments.is_some() => Arc::new(
                mc_bamboo_data::TagSet::from_table(mc_bamboo_data::tag_set::built_in_table())
                    .map_err(std::io::Error::other)?,
            ),
            None => Arc::clone(mc_bamboo_data::TagSet::built_in()),
        },
    };
    let registries = match previous {
        Some(last) => last.bound.registries.clone(),
        None => {
            let registries = world
                .as_deref()
                .map(|world| mc_bamboo_data::world_registries::WorldRegistries::new(&world.tables))
                .transpose()
                .map_err(std::io::Error::other)?
                .flatten();
            // 时间线按开世界时的标签展开到各维度；包没碰时间线时不建，读者走核心快路径。
            // Timelines are expanded per dimension from the tags at world open; nothing is built
            // when packs leave timelines alone, and readers take the core fast path.
            let timelines = world_registries::timeline::timeline_set(
                world
                    .as_deref()
                    .and_then(|world| world.tables.timelines.as_deref()),
                &tag_snapshot,
            );
            match timelines {
                Some(set) => {
                    let keys = registries
                        .as_ref()
                        .and_then(|world| world.keys(mc_bamboo_data::keyed::WORLD_CLOCK))
                        .unwrap_or_default();
                    let set = set.with_clocks(keys);
                    Some(
                        mc_bamboo_data::world_registries::WorldRegistries::with_timelines(
                            registries,
                            Arc::new(set),
                        ),
                    )
                }
                None => registries,
            }
            .map(Arc::new)
        }
    };
    let bound = mc_bamboo_data::WorldData { tags, registries };
    // 官方先装好标签和世界表再建其余的可重载资源：这条线程从这里起读新的这一代，建完
    // 恢复原来的绑定。
    // The official server installs the tags and world registries before it builds the other
    // reloadable resources: from here this thread reads the new generation, and the previous
    // binding returns once the build is done.
    let _bound = bound.bind();
    let tag_frames = if let Some(last) = previous.filter(|last| last.tag_snapshot == tag_snapshot) {
        Arc::clone(&last.tag_frames)
    } else if *tag_snapshot == TagSnapshot::default() {
        network::NetworkTags::core()
    } else {
        Arc::new(network::NetworkTags::encode(&tag_snapshot).map_err(std::io::Error::other)?)
    };
    let recipes = recipes::build(&resources, &tag_snapshot, previous)?;
    let recipe_source = recipes
        .as_ref()
        .map(|r| mc_bamboo_recipes::RecipeSource::new(Arc::clone(&r.registry)))
        .unwrap_or_default()
        .with_tags(&tag_snapshot);
    let server_tags = reloadable_tags::ReloadableTags::build(&resources)?;
    let loot = table_overrides::build(
        &resources,
        &tag_snapshot,
        &server_tags,
        trades.as_deref(),
        enchantments.as_ref(),
        previous.map(|p| &p.loot),
    )?;
    // 燃料数值跟着战利品族那一代走；战利品族没换时沿用上一代的求值，机器不用重新绑定。
    // Fuel numbers follow the generation of the loot family; when that did not change the
    // previous evaluation is kept, so machines need not rebind.
    let numbers = match previous.filter(|last| Arc::ptr_eq(&last.loot, &loot)) {
        Some(last) => last.numbers.clone(),
        None => fuel_numbers::LootFuelNumbers::of(&loot),
    };
    let recipe_source = recipe_source.with_fuel_numbers(
        numbers
            .clone()
            .map(|n| n as Arc<dyn mc_bamboo_recipes::FuelNumbers>),
    );
    // 进度判据里的 `player` 谓词在这里编译，按名字引用的谓词和 `#标签` 看这一代。
    // The `player` predicates of advancement criteria compile here; predicates referenced
    // by name and `#tags` resolve in this generation.
    let advancements =
        loot.scope(|| advancements::build(&resources, &tag_snapshot, &recipe_source))?;
    // 官方先装好标签和可重载注册表再编译函数：函数里的 `#标签` 参数、谓词和修饰器的名字
    // 在编译时就按这一代解析。
    // The official server loads the tags and the reloadable registries before it compiles
    // functions: `#tag` arguments and predicate / modifier names inside a function resolve
    // against this generation at compile time.
    let functions =
        loot.scope(|| tag_snapshot.with_parser(|| FunctionLibrary::load(&resources, compiler)))?;
    Ok((
        DataGeneration {
            world_root: generated
                .and_then(std::path::Path::parent)
                .map(std::path::Path::to_owned),
            #[cfg(any(test, feature = "oracle-samples"))]
            server_tags,
            id,
            functions,
            tag_snapshot,
            tag_frames,
            world,
            startup_changes,
            generation,
            trades,
            recipe_source,
            advancements,
            recipes,
            bound,
            loot,
            numbers,
        },
        crate::structure_template::Index::scan(generated, &resources)?,
    ))
}

fn check_enabled_packs(repository: &Repository, config: &PackConfig) -> std::io::Result<()> {
    let absent = config
        .enabled
        .iter()
        .filter(|id| !id.starts_with("plugin/") && repository.pack(id).is_none())
        .map(String::as_str)
        .collect::<Vec<_>>();
    if !absent.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!(
                "这个世界启用了数据包 {}，但现在找不到。请把它们放回世界文件夹的 datapacks 里",
                absent.join("、")
            ),
        ));
    }
    Ok(())
}

fn refresh_plugin_folders(
    repository: &mut Repository,
    plugins: Option<&mc_bamboo_plugin::HookTable>,
) {
    if let Some(hooks) = plugins {
        repository.set_plugin_folders(
            hooks
                .plugins()
                .iter()
                .filter(|p| !p.disabled())
                .map(|p| (p.id().to_owned(), p.datapack().to_owned()))
                .collect(),
        );
    }
}

impl PackState {
    /// 在创建维度目录前验证旧档选中的包，同时保留实际读取的关卡文件名。
    /// Validate the saved selection before creating dimension directories and report the level file used.
    ///
    /// 没有 `level.dat` 的新世界照官方 `Main.loadOrCreateConfig` 用 `initial` 选包；这时找不到的
    /// 包只记 `Missing data pack`（`configurePackRepository`），不拒开：新世界还没有引用包内容
    /// 的存档。
    ///
    /// A new world without `level.dat` picks its packs from `initial`, as vanilla
    /// `Main.loadOrCreateConfig` does; a pack that is not found is then only logged as
    /// `Missing data pack` (`configurePackRepository`) instead of refusing to open, since no
    /// saved data refers to pack content yet.
    pub(crate) fn open_world(
        dir: &mc_bamboo_storage::world_dir::WorldDir,
        loaded: &mc_bamboo_storage::world_dir::LoadedLevel,
        permission: u8,
        new_world: &crate::world_options::WorldGenConfig,
        initial: &crate::server_properties::InitialDataPacks,
        selection: Option<&crate::world_options::PresetSelection>,
        plugins: Option<&mc_bamboo_plugin::HookTable>,
    ) -> std::io::Result<Self> {
        use mc_bamboo_storage::world_dir::LevelSource;
        let saved = matches!(loaded.source, LevelSource::Primary | LevelSource::Fallback);
        let config = if saved {
            loaded
                .data
                .data_packs
                .as_ref()
                .map(|packs| PackConfig {
                    enabled: packs.enabled.clone(),
                    disabled: packs.disabled.clone(),
                })
                .unwrap_or_default()
        } else {
            PackConfig {
                enabled: initial.enabled.clone(),
                disabled: initial.disabled.clone(),
            }
        };
        let folder = dir.root().join("datapacks");
        let result = (|| {
            if saved
                && config
                    .enabled
                    .iter()
                    .any(|id| id != mc_bamboo_datapack::VANILLA)
                && !folder.try_exists()?
            {
                check_enabled_packs(&Repository::new(None), &config)?;
            }
            Self::open_checked(Some(folder), &config, permission, plugins, saved)
        })();
        let state = result.map_err(|error| {
            let file = if loaded.source == LevelSource::Fallback {
                dir.level_dat_old()
            } else {
                dir.level_dat()
            };
            std::io::Error::new(error.kind(), format!("{}: {error}", file.display()))
        })?;
        state.check_generation(dir, loaded, new_world, selection)?;
        Ok(state)
    }

    /// 在用的生成定义还不支持，或者被过滤时，官方
    /// 会照包生成并存盘，这里生成出来的地形不同，所以在建目录、写任何文件之前拒开，报出包、
    /// 注册表和键。没有包改动未接入的启动表时什么都不做。
    ///
    /// When a pack changes an unsupported generation definition in use, the official server generates and
    /// saves with it and the terrain here would differ, so the world is refused before any
    /// directory or file is written, naming the pack, registry and key.
    fn check_generation(
        &self,
        dir: &mc_bamboo_storage::world_dir::WorldDir,
        loaded: &mc_bamboo_storage::world_dir::LoadedLevel,
        new_world: &crate::world_options::WorldGenConfig,
        selection: Option<&crate::world_options::PresetSelection>,
    ) -> std::io::Result<()> {
        use mc_bamboo_storage::world_dir::LevelSource;
        let definitions = self.data.world.as_ref().map(|world| &world.dimensions);
        if self.data.startup_changes.is_empty()
            && self.data.generation.is_none()
            && definitions.is_none_or(|d| d.is_empty())
        {
            return Ok(());
        }
        // 和开世界后选生成参数的规则一致：读得懂的存档设置优先，否则用配置建新的。
        // The same rule that later picks the generation config: saved settings that decode win,
        // otherwise new ones come from the configuration.
        let saved = matches!(loaded.source, LevelSource::Primary | LevelSource::Fallback)
            .then(|| {
                mc_bamboo_storage::world_dir::read_saved_data_at(
                    &dir.saved_data("minecraft:world_gen_settings"),
                )
            })
            .flatten()
            .filter(|data| crate::world_gen_settings::decode(data).is_some());
        let mut config = saved
            .as_ref()
            .and_then(|data| {
                crate::world_gen_settings::decode_in(data, self.data.generation.as_deref())
            })
            .unwrap_or_else(|| new_world.clone());
        config.bind_generation(self.data.generation.as_ref(), saved.is_none());
        let preset = saved
            .is_none()
            .then(|| selection.map_or_else(|| new_world.level_type.id(), |s| s.key.as_str()));
        if saved.is_none()
            && let Some(d) = definitions
        {
            d.preset(&mut config, selection);
        }
        let baked = definitions.is_some_and(|d| d.bake(&mut config));
        if let Some(context) = &self.data.generation {
            world_registries::generation::prepare(context, &config).map_err(|message| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!(
                        "{}: {message}; the world was not opened and the save is unchanged",
                        dir.root().join("datapacks").display()
                    ),
                )
            })?;
        }
        let settings = match saved {
            Some(data) => {
                let saved = crate::world_gen_settings::with_all_stems(data);
                if baked {
                    crate::world_gen_settings::with_overworld(saved, &config)
                } else {
                    saved
                }
            }
            None => crate::world_gen_settings::encode(&config),
        };
        let conflicts = world_registries::generation::conflicts(
            &self.data.startup_changes,
            &settings,
            preset,
            self.data
                .generation
                .as_ref()
                .map(|context| &context.pack_links),
        );
        if conflicts.is_empty() {
            return Ok(());
        }
        let shown = conflicts.iter().take(16).cloned().collect::<Vec<_>>();
        let more = match conflicts.len() - shown.len() {
            0 => String::new(),
            rest => format!(" (+{rest} more)"),
        };
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "{}: data packs change world generation definitions that this server does not apply yet: {}{more}; the world was not opened and the save is unchanged",
                dir.root().join("datapacks").display(),
                shown.join(", ")
            ),
        ))
    }

    /// 开服时同步加载（官方在开服前加载完数据包）。`folder` 是世界目录下的 `datapacks`，
    /// `config` 是 `level.dat` 里的启用列表。
    ///
    /// The synchronous load at startup (the official server loads data packs before it
    /// starts). `folder` is the world's `datapacks` directory and `config` the enabled
    /// list from `level.dat`.
    pub(crate) fn open(
        folder: Option<PathBuf>,
        config: &PackConfig,
        permission: u8,
    ) -> std::io::Result<Self> {
        Self::open_with_plugins(folder, config, permission, None)
    }

    pub(crate) fn open_with_plugins(
        folder: Option<PathBuf>,
        config: &PackConfig,
        permission: u8,
        plugins: Option<&mc_bamboo_plugin::HookTable>,
    ) -> std::io::Result<Self> {
        Self::open_checked(folder, config, permission, plugins, true)
    }

    /// `require_enabled` 为真时选中表里找不到的包让开服失败（已有存档），否则只记日志。
    ///
    /// With `require_enabled`, an enabled pack that is not found fails the start (a saved
    /// world); otherwise it is only logged.
    fn open_checked(
        folder: Option<PathBuf>,
        config: &PackConfig,
        permission: u8,
        plugins: Option<&mc_bamboo_plugin::HookTable>,
        require_enabled: bool,
    ) -> std::io::Result<Self> {
        let generated = folder
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(|p| p.join("generated"));
        let mut repository = Repository::new(folder);
        refresh_plugin_folders(&mut repository, plugins);
        let (configured, sources) = repository.configure(config);
        sources.validate(|id| {
            config.enabled.iter().any(|s| s == id) || !config.disabled.iter().any(|s| s == id)
        })?;
        if require_enabled {
            check_enabled_packs(&repository, config)?;
        }
        let compiler = library::Compiler {
            commands: plugins
                .filter(|hooks| !hooks.parity())
                .map(|hooks| Arc::new(crate::command::plugin_commands(hooks))),
            permission,
        };
        let (data, templates) = load(
            &repository,
            &configured.enabled,
            &sources,
            &compiler,
            1,
            None,
            generated.as_deref(),
        )?;
        info!(
            packs = %repository.display_selected(),
            functions = data.functions.function_count(),
            tags_overridden = data.tags_overridden(),
            "loaded data packs"
        );
        // 开服时还没有玩家：进服的人在配置阶段拿到的就是这一份标签。标签和启动表不对进程
        // 生效：给这个世界干活的线程各自绑这一代（世界线程在 `World::build` 和每刻开头，
        // 后台线程经 `shared`）。
        // Nobody is online at startup: joining players get these tags in the configuration
        // phase. Tags and startup registries do not take effect for the process: each thread
        // working for this world binds this generation (the world thread in `World::build` and
        // at the start of every tick, background threads through `shared`).
        let data = Arc::new(data);
        let shared = mc_bamboo_data::world_data::Shared::new(data.bound.clone());
        Ok(Self {
            committed_config: configured,
            plugins: plugins.cloned(),
            repository,
            templates: Arc::new(crate::structure_template::Templates::new(
                generated, templates,
            )),
            data,
            post_reload: true,
            function_permission: permission,
            commands: compiler.commands,
            schedule: schedule::TimerQueue::default(),
            shared,
            tags_changed: false,
            connections: None,
            pending: None,
            target: None,
            queued: None,
        })
    }

    /// 现在算数的选中表：已经要求但还没换进来的那份，没有就是仓库里的。
    ///
    /// The selection that counts right now: the one asked for but not yet swapped in,
    /// otherwise the repository's.
    pub(crate) fn selection(&self) -> Vec<String> {
        self.target
            .clone()
            .unwrap_or_else(|| self.repository.selected().to_vec())
    }

    pub(crate) fn is_selected(&self, id: &str) -> bool {
        match &self.target {
            Some(target) => target.iter().any(|selected| selected == id),
            None => self.repository.is_selected(id),
        }
    }

    /// 只更新可见目录，列包不修改存档中的启停配置。
    /// Refresh discovery without changing the saved pack configuration.
    pub(crate) fn refresh_listing(&mut self) {
        // 插件来源跟随已安装的数据代，列包只重新扫描这些来源。
        // The installed generation owns the plugin sources. Listing rescans those sources.
        self.repository.reload();
    }

    /// 要写进 `level.dat` 的 `DataPacks`。
    ///
    /// The `DataPacks` to write to `level.dat`.
    pub(crate) fn config(&self) -> PackConfig {
        self.committed_config.clone()
    }

    /// 官方 `MinecraftServer.reloadResources`：按 `selected` 重新加载。加载在后台线程，
    /// 结果由 [`tick`] 在之后某一刻的刻首换进来。已经有一次在跑时，这一次排在它后面。
    ///
    /// Official `MinecraftServer.reloadResources`: reload with `selected`. The load runs
    /// on a background thread and [`tick`] swaps the result in at the start of a later
    /// tick. If a load is already running this one waits behind it.
    pub(crate) fn request_reload(&mut self, selection: Selection, source: Bound) {
        if let Selection::Explicit(selected) = &selection {
            self.target = Some(selected.clone());
        }
        if self.pending.is_some() {
            self.queued = Some((selection, source));
            return;
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let mut repository = self.repository.clone();
        let plugins = self.plugins.clone();
        let discovery = repository.discovery();
        let disabled = self.committed_config.disabled.clone();
        let compiler = library::Compiler {
            commands: self.commands.clone(),
            permission: self.function_permission,
        };
        let id = self.data.id + 1;
        let generated = self.templates.generated().map(std::path::Path::to_owned);
        let scan_sequence = self.templates.sequence();
        let previous = Arc::clone(&self.data);
        let work = move || {
            refresh_plugin_folders(&mut repository, plugins.as_ref());
            let result = (|| {
                let (selected, sources) = match selection {
                    Selection::Explicit(selected) => {
                        let sources = repository.reload();
                        sources.validate(|id| selected.iter().any(|s| s == id))?;
                        (selected, sources)
                    }
                    Selection::Discover => {
                        let (selected, sources) = repository.discover_new(&disabled);
                        sources.validate(|id| !disabled.iter().any(|s| s == id))?;
                        (selected, sources)
                    }
                };
                let (data, templates) = load(
                    &repository,
                    &selected,
                    &sources,
                    &compiler,
                    id,
                    Some(&previous),
                    generated.as_deref(),
                )?;
                Ok(Loaded {
                    discovery,
                    templates,
                    scan_sequence,
                    repository,
                    selected,
                    data,
                })
            })();
            let _ = sender.send(result);
        };
        let worker = std::thread::Builder::new()
            .name("bamboo-datapack".to_owned())
            .spawn(work)
            .inspect_err(|error| warn!("Failed to start data pack loader: {error}"))
            .ok();
        self.pending = Some(Pending {
            receiver,
            source,
            worker,
        });
    }

    /// 改用世界给的「现在这一代」单元格（入站通道两端共用的那个），并把当前这一代发布
    /// 进去。`World::build` 开完档、起任何线程之前调一次。
    ///
    /// Switch to the cell of the "current generation" the world provides (the one both ends
    /// of the inbound channel share) and publish the current generation into it.
    /// `World::build` calls this once after opening the save and before any thread starts.
    pub(crate) fn adopt_shared(&mut self, cell: &Arc<mc_bamboo_data::world_data::Shared>) {
        cell.publish(&self.data.bound);
        self.shared = Arc::clone(cell);
    }

    /// 测试用：等后台加载交回结果。
    ///
    /// For tests: wait for the background load to hand its result back.
    #[cfg(any(test, feature = "oracle-samples"))]
    pub(crate) fn wait_for_reload(&mut self) {
        while self.pending.is_some() && !self.poll().is_break() {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    /// 还在等后台加载。 / Still waiting for the background load.
    pub(crate) fn is_loading(&self) -> bool {
        self.pending.is_some()
    }

    /// 收一次后台结果。`Break` 表示这一刻换了代或者加载失败了（要通知来源）。
    ///
    /// Poll the background result once. `Break` means a swap happened or the load failed
    /// (the source must be told).
    fn poll(&mut self) -> std::ops::ControlFlow<Option<Bound>> {
        use std::ops::ControlFlow;
        let Some(pending) = &self.pending else {
            return ControlFlow::Continue(());
        };
        let source = pending.source;
        let result = match pending.receiver.try_recv() {
            Err(TryRecvError::Empty) => return ControlFlow::Continue(()),
            Err(TryRecvError::Disconnected) => {
                Err(std::io::Error::other("loader exited without a result"))
            }
            Ok(result) => result,
        };
        self.pending = None;
        if self.queued.is_none() {
            self.target = None;
        }
        match result.and_then(|loaded| self.install(loaded)) {
            Ok(()) => ControlFlow::Break(None),
            Err(error) => {
                warn!("Failed to load data packs: {error}");
                ControlFlow::Break(Some(source))
            }
        }
    }

    fn install(&mut self, mut loaded: Loaded) -> std::io::Result<()> {
        self.tags_changed = !Arc::ptr_eq(&self.data.tag_frames, &loaded.data.tag_frames);
        if self.tags_changed
            && let Some(connections) = &self.connections
        {
            connections.publish(&loaded.data.tag_frames);
        }
        self.templates
            .reload(loaded.templates, loaded.scan_sequence);
        loaded.repository.set_selected(&loaded.selected);
        self.committed_config = loaded.repository.config();
        self.repository
            .accept_scan(loaded.repository, loaded.discovery);
        let old = std::mem::replace(&mut self.data, Arc::new(loaded.data));
        // 主控线程从这一刻起读新的一代；后台线程和连接任务下一件活起读新的；岛在下一次
        // 派出时带上新的一代，一刻之内从头到尾读同一代。
        // The master thread reads the new generation from this moment; background threads and
        // connection tasks from their next piece of work; an island takes the new generation
        // with its next dispatch and reads one generation for the whole of a tick.
        if old.bound.is_current() {
            self.data.bound.rebind();
        }
        self.shared.publish(&self.data.bound);
        // 这条线程只析构旧的一代，不读标签也不读启动表，所以不绑定。
        // This thread only drops the old generation and reads neither tags nor startup
        // registries, so it binds nothing.
        let _ = std::thread::Builder::new()
            .name("bamboo-datapack-drop".to_owned())
            .spawn(move || drop(old));
        self.post_reload = true;
        Ok(())
    }
}

/// 函数的来源（官方 `ServerFunctionManager.getGameLoopSender`）：服务器来源，权限固定是
/// `GAMEMASTER`（和 `function-permission-level` 无关，那个只管编译），静默。
///
/// The source of tick functions (official `ServerFunctionManager.getGameLoopSender`): the
/// server source with the permission fixed at `GAMEMASTER` (independent of
/// `function-permission-level`, which only governs compilation), silent.
pub(crate) fn game_loop_sender(region: &Region) -> Bound {
    Bound {
        permission: Some(mc_bamboo_command::permission::GAMEMASTERS),
        function: false,
        ..Bound::current(region, console::SOURCE).silenced()
    }
}

/// 官方补全请求要用的数据包状态快照：从主控的权威副本拷出，交给岛上的补全函数。
/// 函数名和标签名排序后给出，让补全结果不随 `HashMap` 的迭代顺序变。
///
/// The data pack state snapshot for official suggestions: copied from the master's
/// authoritative state and handed to the island's suggestion functions. Function and
/// tag names are sorted so the result does not depend on `HashMap` iteration order.
pub(crate) fn suggestion_snapshot(
    global: &Global,
) -> crate::command::datapack_suggestions::Snapshot {
    use crate::command::datapack_suggestions::Snapshot;
    let packs = &global.packs;
    let library = &packs.data.functions;
    let mut function_names: Vec<String> = library.function_names().map(str::to_owned).collect();
    function_names.sort_unstable();
    let mut tag_names: Vec<String> = library.tag_names().map(str::to_owned).collect();
    tag_names.sort_unstable();
    // 官方 `SELECTED_PACKS` / `UNSELECTED_PACKS` 都先 `escapeIfRequired`，后者还过滤
    // 要求的 feature flag 没开的包，再排除已启用的。
    // Official `SELECTED_PACKS` / `UNSELECTED_PACKS` both apply `escapeIfRequired`; the
    // latter also filters packs whose requested feature flags are off and drops the
    // already-selected ones.
    let selected_packs: Vec<String> = packs
        .repository
        .selected()
        .iter()
        .map(|id| escape_if_required(id))
        .collect();
    let unselected_packs: Vec<String> = packs
        .repository
        .available()
        .filter(|pack| pack.features_enabled() && !packs.repository.is_selected(&pack.id))
        .map(|pack| escape_if_required(&pack.id))
        .collect();
    Snapshot {
        function_names,
        tag_names,
        schedule_ids: packs.schedule.event_ids(),
        selected_packs,
        unselected_packs,
    }
}

/// 这一刻函数阶段有没有事要做。没有时主控不用为它借岛。重载还在后台加载时没有：加载要好些刻，
/// 每刻都把全部岛拼起来等它，全服会一直顿到加载完。
///
/// Whether the function phase has anything to do this tick. If not, the master need not
/// borrow islands for it. A reload still loading in the background is not work: it takes many
/// ticks, and joining every island each tick to wait for it would stall the server until then.
pub(crate) fn has_work(global: &Global) -> bool {
    let packs = &global.packs;
    packs.pending.as_ref().is_some_and(Pending::is_done)
        || (packs.post_reload && !packs.data.functions.load.is_empty())
        || (!global.functions_on_islands && !packs.data.functions.tick.is_empty())
}

/// 函数阶段，在每刻最前面（官方 `tickChildren` 的第一件事 `functionManager.tick()`）：
/// 先收后台重载的结果，换代后第一刻跑 `#minecraft:load`，然后每刻跑 `#minecraft:tick`。
///
/// The function phase at the very start of a tick (official `functionManager.tick()`,
/// the first thing in `tickChildren`): receive a background reload, run
/// `#minecraft:load` on the first tick after a swap, then `#minecraft:tick` every tick.
pub(crate) fn tick(global: &mut Global, region: &mut Region) {
    let previous = global.packs.data.id;
    if let std::ops::ControlFlow::Break(outcome) = global.packs.poll() {
        if let Some(source) = outcome {
            source.enter(|| feedback::reload_failed(region, source.id));
        } else {
            // 官方 `PlayerList.reloadResources`：换代后每名玩家重收配方同步表和初始配方书。
            // 函数阶段借着整个世界，`region` 里是全部玩家。
            // Official `PlayerList.reloadResources`: after the swap every player gets the
            // recipe sync tables and the initial recipe book again. The function phase
            // borrows the whole world, so `region` holds every player.
            global.publish(region);
            region.bind_workstation_recipes(global.packs.data.recipe_source());
            crate::advancements::reload(region);
            region.links.broadcast(&global.packs.data.tag_frames.play);
            crate::recipe_book::resend_after_reload(region);
            crate::plugin::world_events::reload(global, previous);
        }
        if let Some((selection, source)) = global.packs.queued.take() {
            global.packs.request_reload(selection, source);
        }
    }
    if !global.tick_rate.snapshot.runs_normally {
        return;
    }
    let data = Arc::clone(&global.packs.data);
    let load = std::mem::take(&mut global.packs.post_reload);
    // 多岛时 `#tick` 由各岛在自己的线程上跑（[`tick_island`]）；`#load` 一次重载只跑一次，
    // 留在主控上、看得见整个世界。
    // With several islands each island runs `#tick` on its own thread ([`tick_island`]);
    // `#load` runs once per reload and stays on the master, which sees the whole world.
    let islands = global.functions_on_islands;
    // 这一刻的全部函数是一批：整份全局快照只在最后发布一次，不是每个函数一次。
    // All of this tick's functions form one batch: the full global snapshot is published
    // once at the end, not once per function.
    exec::batch(&mut GlobalPort::Direct(global), region, |port, region| {
        if load {
            run_all(port, region, &data.functions.load);
        }
        if !islands {
            run_all(port, region, &data.functions.tick);
        }
    });
}

/// 多岛时一个岛这一刻的函数（用户决定 2026-11-28 第 1 条）：在岛自己的线程上先跑
/// `#minecraft:tick`，再跑主控发来的到期计划事件（官方的先后：`functionManager.tick()` 在
/// `ServerLevel.tickTime` 的 `scheduledEvents.tick` 之前）。来源和官方一样是静默的服务器
/// 来源；选择器只看得见这个岛上的实体。函数库读岛上的全局快照，全局类命令经 `port`
/// 排队、交回时落地。`primary` 见 [`exec::keeps_global`]。
///
/// One island's functions for this tick with several islands (user decision 2026-11-28,
/// item 1): on the island's own thread, `#minecraft:tick` first, then the due scheduled
/// events the master handed over (the official order: `functionManager.tick()` precedes
/// `scheduledEvents.tick` in `ServerLevel.tickTime`). The source is the silent server
/// source as in the official code; selectors see only this island's entities. The
/// library comes from the island's global snapshot and global commands are queued through
/// `port` to land at hand-back. For `primary` see [`exec::keeps_global`].
pub(crate) fn tick_island(port: &mut GlobalPort<'_>, region: &mut Region, primary: bool) {
    // 岛合回一个以后主控接着跑 `#tick`，但已经发到岛上的计划事件还是在这里跑完。
    // Once the islands merge back into one the master runs `#tick` again, but scheduled
    // events already handed to the island still run here.
    if !region.global.ticking.runs_normally {
        return;
    }
    let ticking =
        region.global.functions_on_islands && !region.global.data.functions.tick.is_empty();
    run_island_functions(port, region, primary, ticking);
}

/// [`tick_island`] 的主体：`ticking` 时先跑 `#minecraft:tick`，再跑 `region` 里的到期计划
/// 事件。主控替家岛补上丢掉的刻、合岛前跑只有一边拿着的批次时也用它。
///
/// The body of [`tick_island`]: `#minecraft:tick` first when `ticking`, then the due
/// scheduled events in `region`. The master also uses it when making up the ticks a
/// home dropped, and for batches held by one side before a merge.
pub(crate) fn run_island_functions(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    primary: bool,
    ticking: bool,
) {
    if !ticking && region.due_functions.is_empty() {
        return;
    }
    let data = Arc::clone(&region.global.data);
    // 函数在岛自己的快照上试做计分板 / 命令存储的写（`global::with_shadow`），让同一刻里
    // 后面的命令读得到。函数跑完把这两份换回刻首的权威快照：岛这一刻剩下的逻辑看到的和
    // 以前一样，别的岛也都是这一份；这些写在交回时由主控落到权威副本上。
    // Functions apply scoreboard / storage writes to the island's own snapshot
    // (`global::with_shadow`) so later commands of the tick read them. Afterwards the two
    // parts go back to the authoritative snapshot from the start of the tick: the rest of
    // the island's tick sees what it always did, the same as every other island, and the
    // writes land on the authoritative copy at hand-back.
    let scoreboard = Arc::clone(&region.global.scoreboard);
    let storage = region.global.command_storage.clone();
    if ticking {
        exec::as_island(primary, || run_all(port, region, &data.functions.tick));
    }
    // 取走再放回，保住这块缓冲的容量（稳态下不分配）。
    // Take and put back so the buffer keeps its capacity (no steady-state allocation).
    let mut due = std::mem::take(&mut region.due_functions);
    for batch in due.drain(..) {
        exec::as_island(primary, || {
            run_all(port, region, &batch.functions);
        });
    }
    if region.due_functions.is_empty() {
        region.due_functions = due;
    }
    if matches!(port, GlobalPort::Queued(_)) {
        region
            .entities
            .track_score_removals(scoreboard.tracks_removals());
        region.global.scoreboard = scoreboard;
        region.global.command_storage = storage;
    }
}

/// 官方 `ServerFunctionManager.executeTagFunctions`。
///
/// Official `ServerFunctionManager.executeTagFunctions`.
pub(crate) fn run_all(port: &mut GlobalPort<'_>, region: &mut Region, functions: &[Arc<Function>]) {
    if functions.is_empty() {
        return;
    }
    let sender = game_loop_sender(region);
    let began = Instant::now();
    for function in functions {
        let started = Instant::now();
        execute(port, region, function, sender);
        FUNCTION_TIMES.with_borrow_mut(|times| {
            if let Some(times) = times {
                times.push(crate::lag::Named {
                    name: function.id.to_string(),
                    ms: started.elapsed().as_secs_f64() * 1e3,
                });
            }
        });
    }
    FUNCTIONS_SPENT.set(FUNCTIONS_SPENT.get() + began.elapsed());
}

thread_local! {
    /// 这条线程上的 `#tick` 和计划函数总共花了多久。
    /// Time spent in `#tick` and scheduled functions on this thread.
    static FUNCTIONS_SPENT: Cell<Duration> = const { Cell::new(Duration::ZERO) };
    /// 要逐个计时的时候才有。 / Present only while timing each function.
    static FUNCTION_TIMES: RefCell<Option<Vec<crate::lag::Named>>> = const { RefCell::new(None) };
}

/// 取走这条线程上到现在为止的函数耗时。 / Take the function time of this thread so far.
pub(crate) fn take_functions_spent() -> Duration {
    FUNCTIONS_SPENT.take()
}

/// 从现在起给这条线程上的每个函数分别计时，直到 [`take_function_times`]。
/// Time each function on this thread from now on, until [`take_function_times`].
pub(crate) fn time_functions() {
    FUNCTION_TIMES.set(Some(Vec::new()));
}

/// 停止计时，返回各函数的耗时，慢的在前。 / Stop timing and return each function, slowest first.
pub(crate) fn take_function_times() -> Vec<crate::lag::Named> {
    let mut times = FUNCTION_TIMES.take().unwrap_or_default();
    times.sort_by(|a, b| b.ms.total_cmp(&a.ms));
    times.truncate(5);
    times
}

/// 官方 `ServerFunctionManager.execute`：不带参数实例化（宏函数直接跳过），在自己的
/// 上下文里跑完。
///
/// Official `ServerFunctionManager.execute`: instantiate without arguments (macro
/// functions are skipped) and run to completion in a context of its own.
pub(crate) fn execute(
    port: &mut GlobalPort<'_>,
    region: &mut Region,
    function: &Arc<Function>,
    sender: Bound,
) {
    let Ok(body) = function.instantiate(None) else {
        return;
    };
    exec::in_context(
        port,
        &mut crate::command::CommandWorld::single(region),
        |_, _| {
            exec::queue_call(&function.id, body, sender, Callback::EMPTY, false);
        },
    );
}

/// `PackLocationInfo.createChatLink`：方括号里的包 id，绿色（启用）或红色（没启用），
/// 悬停显示标题和描述。
///
/// `PackLocationInfo.createChatLink`: the pack id in square brackets, green (enabled) or
/// red (not enabled), with the title and description on hover.
pub(crate) fn chat_link(pack: &mc_bamboo_datapack::Pack, enabled: bool) -> Component {
    use mc_bamboo_datapack::PackSource;
    use mc_bamboo_protocol::text::Color;
    // `PackSource.decorate`：`pack.nameAndSource`（id，来源），灰色。
    // `PackSource.decorate`: `pack.nameAndSource` (id, source) in grey.
    let decorated = Component::translate(
        "pack.nameAndSource",
        [
            Component::text(pack.id.clone()).into(),
            Component::translate(pack.source.translation_key(), []).into(),
        ],
    )
    .color(Color::Gray);
    let title = match pack.source {
        PackSource::BuiltIn => Component::translate(pack.title.clone(), []),
        PackSource::World | PackSource::Plugin => Component::text(pack.title.clone()),
    };
    let hover = Component::text("")
        .extra(title)
        .extra(Component::text("\n"))
        .extra(description(&pack.meta.description));
    // `ComponentUtils.wrapInSquareBrackets` 是 `chat.square_brackets`。
    // `ComponentUtils.wrapInSquareBrackets` is `chat.square_brackets`.
    Component::translate("chat.square_brackets", [decorated.into()])
        .color(if enabled { Color::Green } else { Color::Red })
        .insertion(escape_if_required(&pack.id))
        .hover_show_text(hover)
}

/// 包描述的文本组件。字符串和 `{"text"}` / `{"translate"}` 这两种最常见的写法照样显示，
/// 别的写法退回成 JSON 原文。
///
/// The pack description as a text component. Strings and the common `{"text"}` /
/// `{"translate"}` forms are shown as such; anything else falls back to its JSON text.
fn description(value: &serde_json::Value) -> Component {
    let field = |name: &str| value.get(name).and_then(serde_json::Value::as_str);
    match (value.as_str(), field("text"), field("translate")) {
        (Some(text), _, _) | (None, Some(text), _) => Component::text(text),
        (None, None, Some(key)) => Component::translate(key, []),
        _ => Component::text(value.to_string()),
    }
}

/// Brigadier `StringArgumentType.escapeIfRequired`：有不能裸写的字符时加双引号并转义。
///
/// Brigadier `StringArgumentType.escapeIfRequired`: quote and escape when some character
/// may not appear unquoted.
pub(crate) fn escape_if_required(text: &str) -> String {
    let bare = text
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+'));
    if bare {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for character in text.chars() {
        if matches!(character, '\\' | '"') {
            out.push('\\');
        }
        out.push(character);
    }
    out.push('"');
    out
}

/// 命令对拍的每道题有独立的包目录。 / Each command case has a private pack directory.
#[cfg(feature = "oracle-samples")]
pub(crate) mod command_fixture {
    use super::PackState;
    use std::fmt::Write;
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicU64, Ordering},
    };

    pub(crate) fn install(packs: &mut PackState) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/agent-tmp");
        fs::create_dir_all(&base).unwrap();
        let folder = loop {
            let dir = base.join(format!(
                "execute-packs-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => break dir,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("{e}"),
            }
        };
        let write_pack = |name: &str| {
            fs::create_dir(folder.join(name)).unwrap();
            fs::write(
                folder.join(name).join("pack.mcmeta"),
                r#"{"pack":{"description":"x","min_format":121,"max_format":121}}"#,
            )
            .unwrap();
        };
        packs.repository = mc_bamboo_datapack::Repository::new(Some(folder.clone()));
        write_pack("active");
        packs.committed_config = packs.repository.configure(&super::PackConfig::default()).0;
        write_pack("extra");
        packs.repository.reload();
        folder
    }

    pub(crate) fn record(packs: &mut PackState, folder: PathBuf, out: &mut String) {
        if packs.pending.is_some() {
            let previous = packs.data.id;
            packs.wait_for_reload();
            assert_eq!(packs.data.id, previous + 1, "重载未安装");
            write!(out, "reload:{};", packs.repository.selected().join(",")).unwrap();
        }
        let file = folder.join("new/pack.mcmeta");
        if file.is_file() {
            let meta: serde_json::Value = serde_json::from_slice(&fs::read(file).unwrap()).unwrap();
            let mut fields: Vec<_> = meta["pack"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            fields.sort();
            write!(out, "created:{{{}}};", fields.join(", ")).unwrap();
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
