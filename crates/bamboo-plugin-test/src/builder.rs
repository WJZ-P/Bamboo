//! 配置并打开一个测试世界。 / Configure and open a test world.

use crate::{
    EventOutcome, GameMode, Mode, World,
    claims::{self, Claim, Key},
    core::Core,
    engine::{Engine, Progress},
    logs,
    world::Parts,
};
use mc_bamboo_game::plugin_test::{AdminSnapshot, PluginHarness, Setup};
use mc_bamboo_plugin::{HookTable, Loader, Report, abi};
use std::{
    panic::{AssertUnwindSafe, catch_unwind, resume_unwind},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

/// `export_plugin!` 生成的入口。 / The entry point `export_plugin!` generates.
pub type Entry = extern "C" fn() -> *const abi::PluginDescriptor;

/// 在世界启动前登记插件、选好环境。可以克隆，同一份配置开几个世界。
/// Registers plugins and picks the environment before the world starts. Clone it to open several
/// worlds alike.
#[derive(Clone)]
pub struct WorldBuilder {
    pub(crate) mode: Mode,
    plugins: Vec<StaticPlugin>,
    directory: Option<PathBuf>,
    game_mode: Option<GameMode>,
    seed: Option<i64>,
    view_distance: Option<i32>,
    hang_limit: Duration,
    pub(crate) allow_failures: bool,
}

impl Default for WorldBuilder {
    fn default() -> Self {
        Self {
            mode: Mode::default(),
            plugins: Vec::new(),
            directory: None,
            game_mode: None,
            seed: None,
            view_distance: None,
            hang_limit: Duration::from_secs(30),
            allow_failures: false,
        }
    }
}

#[derive(Clone)]
struct StaticPlugin {
    id: String,
    /// 空着就在世界的临时目录里给它建一个。 / Absent: created inside the world's temp directory.
    directory: Option<PathBuf>,
    files: Vec<(PathBuf, Vec<u8>)>,
    entry: Arc<dyn Fn() -> *const abi::PluginDescriptor + Send + Sync>,
    /// 走 [`WorldBuilder::plugin`] 装的。 / Installed through [`WorldBuilder::plugin`].
    checked: bool,
}

/// 上一局留给下一局的东西。 / What one run of the world leaves to the next.
pub(crate) struct Kept {
    pub(crate) root: Arc<tempfile::TempDir>,
    pub(crate) claim: Option<Claim>,
    pub(crate) admin: AdminSnapshot,
}

/// 打开世界走到了哪一步，卡住时说得出是谁。 / How far opening got, to name whoever hangs.
#[derive(Default)]
struct Stage {
    doing: Mutex<String>,
    hooks: Mutex<Option<HookTable>>,
}

impl Stage {
    fn enter(&self, what: String) {
        *self.doing.lock().unwrap_or_else(PoisonError::into_inner) = what;
    }

    /// 没回来的回调；还在装载时是正在装的那个。
    /// Callbacks not returned yet, or the plugin being loaded.
    fn running(&self) -> String {
        let hooks = self.hooks.lock().unwrap_or_else(PoisonError::into_inner);
        match &*hooks {
            Some(hooks) => mc_bamboo_plugin::describe(hooks.running()),
            None => self
                .doing
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        }
    }

    fn describe(&self) -> String {
        let running = self.running();
        if running.is_empty() {
            "opening the world".to_owned()
        } else {
            running
        }
    }
}

/// 打开一个世界的结果，从世界线程交回来。 / An opened world, handed back by its thread.
struct Opened {
    core: Core,
    hooks: Option<HookTable>,
    report: Option<Report>,
}

impl WorldBuilder {
    /// 选择单岛或多岛。 / Select single-island or multi-island execution.
    pub fn mode(mut self, mode: Mode) -> Self {
        self.mode = mode;
        self
    }

    /// 装上一个插件。`entry` 填 `export_plugin!` 生成的 `bamboo_plugin_v1`，别的函数不行。
    ///
    /// 每个世界给它一个空的数据目录，用 [`Self::file`] 往里放配置，或者用 [`Self::directory`]
    /// 换成自己的。用它装的插件在测试里出过错，测试就失败，见 [`Self::allow_failures`]。
    ///
    /// Install a plugin. `entry` is the `bamboo_plugin_v1` made by `export_plugin!`, never another
    /// function. Each world gives it an empty data directory: put configuration there with
    /// [`Self::file`] or replace it with [`Self::directory`]. A plugin installed this way that
    /// errs fails the test, see [`Self::allow_failures`].
    pub fn plugin(mut self, id: &str, entry: Entry) -> Self {
        self.plugins.push(StaticPlugin {
            id: id.to_owned(),
            directory: None,
            files: Vec::new(),
            entry: Arc::new(move || entry()),
            checked: true,
        });
        self
    }

    /// 在刚装的插件的数据目录里放一个文件，插件装载之前写好。
    /// Put a file into the data directory of the plugin just added, before it loads.
    #[track_caller]
    pub fn file(mut self, name: impl AsRef<Path>, contents: impl AsRef<[u8]>) -> Self {
        let file = (name.as_ref().to_owned(), contents.as_ref().to_owned());
        self.latest("file").files.push(file);
        self
    }

    /// 刚装的插件用这个目录，不用临时的。 / Use this data directory for the plugin just added.
    #[track_caller]
    pub fn directory(mut self, directory: impl AsRef<Path>) -> Self {
        self.latest("directory").directory = Some(directory.as_ref().to_owned());
        self
    }

    #[track_caller]
    fn latest(&mut self, what: &str) -> &mut StaticPlugin {
        let plugin = self.plugins.last_mut();
        plugin.unwrap_or_else(|| panic!("`{what}` belongs to a plugin; call `plugin` first"))
    }

    /// 新玩家的游戏模式，缺省是生存。 / Game mode of new players, survival by default.
    pub fn game_mode(mut self, mode: GameMode) -> Self {
        self.game_mode = Some(mode);
        self
    }

    /// 世界种子，缺省 0。 / World seed, 0 by default.
    pub fn seed(mut self, seed: i64) -> Self {
        self.seed = Some(seed);
        self
    }

    /// 视距，缺省 2 个区块，测试跑得快。 / View distance in chunks; the default 2 keeps tests fast.
    pub fn view_distance(mut self, chunks: i32) -> Self {
        self.view_distance = Some(chunks);
        self
    }

    /// 世界多久没有推进一刻就算被插件卡死，缺省 30 秒。
    /// How long without a tick counts as hung by a plugin, 30 seconds by default.
    pub fn hang_limit(mut self, limit: Duration) -> Self {
        self.hang_limit = limit;
        self
    }

    /// 插件出错不让测试失败。只想放过某一次时用 [`World::expect_failures`]，它更窄。
    /// Plugin errors do not fail the test. To accept one occasion, [`World::expect_failures`] is
    /// narrower.
    pub fn allow_failures(mut self) -> Self {
        self.allow_failures = true;
        self
    }

    /// 以 SDK 导出的入口登记插件，目录提供给插件读取自己的配置。这是旧写法：插件出错不让测试失败，
    /// 玩家近处出生是创造、远处是生存。新测试用 [`Self::plugin`]。
    ///
    /// Register the SDK's exported entry point with a directory for plugin configuration. This is
    /// the older way: plugin errors do not fail the test, and players are in creative near the
    /// spawn but in survival far away. New tests use [`Self::plugin`].
    ///
    /// # Safety
    ///
    /// 入口必须返回进程生命周期内有效的描述符，回调必须遵守 SDK 契约。
    /// The entry must return a descriptor valid for the process lifetime, with callbacks
    /// obeying the SDK contract.
    pub unsafe fn register<T: 'static>(
        &mut self,
        id: &str,
        directory: impl AsRef<Path>,
        entry: extern "C" fn() -> *const T,
    ) {
        self.plugins.push(StaticPlugin {
            id: id.to_owned(),
            directory: Some(directory.as_ref().to_owned()),
            files: Vec::new(),
            entry: Arc::new(move || entry().cast()),
            checked: false,
        });
    }

    /// 改为从一个 `plugins/` 目录装载动态库插件，走服务端启动时的同一条发现和装载路径。
    /// 设了目录就不能再静态登记。
    /// Load dynamic library plugins from a `plugins/` directory instead, through the same
    /// discovery and loading path the server uses at startup. Excludes static registration.
    ///
    /// # Safety
    ///
    /// 目录里每个库的入口和回调都必须遵守插件契约。同一个库同一时间只能属于一个世界。
    /// Every library's entry and callbacks must obey the plugin contract, and a library can
    /// belong to one live world at a time.
    pub unsafe fn plugin_directory(&mut self, plugins: impl AsRef<Path>) {
        self.directory = Some(plugins.as_ref().to_owned());
    }

    /// 打开超平坦测试世界并启用插件。装不上、启用失败时说明是哪个插件、为什么。
    /// Open the superflat world and enable the plugins. When one does not load or enable, the
    /// error names it and says why.
    pub fn build(self) -> Result<World, String> {
        self.open(None)
    }

    /// 单岛和多岛各开一个新世界，把 `test` 跑一遍；失败时说明是哪一种。
    /// Run `test` in a fresh single-island world and again in a fresh multi-island one, naming the
    /// mode when it fails.
    #[track_caller]
    pub fn both_modes(self, mut test: impl FnMut(&mut World)) {
        for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
            let builder = self.clone().mode(mode);
            let run = catch_unwind(AssertUnwindSafe(|| {
                let mut world = builder.build().unwrap_or_else(|error| panic!("{error}"));
                test(&mut world);
            }));
            if let Err(panic) = run {
                println!("the test above failed in {mode:?}");
                resume_unwind(panic);
            }
        }
    }

    /// 插件出错算测试失败的那一种。 / Whether plugin errors fail the test.
    fn strict(&self) -> bool {
        self.directory.is_none() && self.plugins.iter().all(|plugin| plugin.checked)
            || self.plugins.iter().any(|plugin| plugin.checked)
    }

    pub(crate) fn open(self, kept: Option<Kept>) -> Result<World, String> {
        if self.directory.is_some() && !self.plugins.is_empty() {
            return Err("a plugin directory excludes static registration".into());
        }
        let strict = self.strict();
        let restarted = kept.is_some();
        let (root, claim, admin) = match kept {
            Some(kept) => (kept.root, kept.claim, Some(kept.admin)),
            None => {
                let root = tempfile::Builder::new()
                    .prefix("bamboo-plugin-test-")
                    .tempdir();
                let root = root.map_err(|error| format!("no temporary directory: {error}"))?;
                (Arc::new(root), self.claim()?, None)
            }
        };
        let captured = strict && logs::install();
        let sink = logs::Sink::default();
        if strict {
            logs::attach(self.plugins.iter().map(|plugin| plugin.id.as_str()), &sink);
        }
        let mut directories = Vec::new();
        for plugin in &self.plugins {
            let directory = match &plugin.directory {
                Some(directory) => directory.clone(),
                None => root.path().join("plugins").join(&plugin.id),
            };
            if !restarted {
                plugin.prepare(&directory).map_err(|error| {
                    format!(
                        "{}: cannot prepare {}: {error}",
                        plugin.id,
                        directory.display()
                    )
                })?;
            }
            directories.push(directory);
        }
        let events: Arc<Mutex<Vec<EventOutcome>>> = Arc::default();
        let stage = Arc::new(Stage::default());
        let job = {
            let (builder, events, stage) = (self.clone(), events.clone(), stage.clone());
            let (directories, save) = (directories.clone(), root.path().join("world"));
            move |_: &Progress| builder.launch(&directories, save, admin, events, &stage)
        };
        // 旧写法的插件照旧在调用的线程上跑：有的测试靠线程局部变量和它对话。
        // Plugins registered the older way stay on the calling thread, where some tests talk to
        // them through thread locals.
        let engine = strict.then(Engine::start);
        let opened = match &engine {
            Some(engine) => engine.run(self.hang_limit, || !stage.running().is_empty(), job),
            None => Ok(job(&Progress::default())),
        };
        let opened = match opened {
            Ok(opened) => opened,
            Err(crate::engine::Failure::Panicked(panic)) => resume_unwind(panic),
            Err(crate::engine::Failure::Stuck) => {
                if let Some(claim) = claim {
                    claim.abandon();
                }
                let (stage, limit) = (stage.describe(), self.hang_limit);
                return Err(format!("{stage} did not return within {limit:?}"));
            }
        };
        let opened = opened.map_err(|error| with_logs(error, &sink))?;
        let world = World::assemble(Parts {
            builder: self,
            core: opened.core,
            hooks: opened.hooks,
            report: opened.report,
            engine,
            claim,
            root,
            directories,
            events,
            sink,
            captured,
            strict,
        });
        if strict && !world.builder_ref().allow_failures {
            let failed = world.failures();
            if failed.iter().any(|failure| failure.disabled.is_some()) {
                world.expect_failures();
                let list: Vec<_> = failed.iter().map(ToString::to_string).collect();
                return Err(with_logs(list.join("; "), world.sink()));
            }
        }
        Ok(world)
    }

    /// 占住这些插件。 / Claim these plugins.
    fn claim(&self) -> Result<Option<Claim>, String> {
        let mut keys = Vec::new();
        for plugin in &self.plugins {
            let instance = (plugin.entry)() as usize;
            if instance == 0 {
                return Err(format!("{}: its entry returned a null pointer", plugin.id));
            }
            let mut wanted = vec![Key::Instance(instance)];
            if plugin.checked {
                wanted.push(Key::Id(plugin.id.clone()));
            }
            if plugin.checked && wanted.iter().any(|key| keys.contains(key)) {
                return Err(format!("{}: added to this world twice", plugin.id));
            }
            keys.extend(wanted);
        }
        if keys.is_empty() {
            return Ok(None);
        }
        let names: Vec<_> = self.plugins.iter().map(|p| format!("`{}`", p.id)).collect();
        claims::take(keys, &names.join(", ")).map(Some)
    }

    /// 在世界线程上装载插件、打开世界。 / Load the plugins and open the world on its thread.
    fn launch(
        &self,
        directories: &[PathBuf],
        save: PathBuf,
        admin: Option<AdminSnapshot>,
        events: Arc<Mutex<Vec<EventOutcome>>>,
        stage: &Stage,
    ) -> Result<Opened, String> {
        let mut report = None;
        let mut failed = None;
        let mut hooks = if let Some(directory) = &self.directory {
            let discovery = mc_bamboo_plugin::discover_all(directory);
            report = discovery.report;
            discovery.hooks
        } else {
            let mut loader = Loader::default();
            loader.set_world(&save);
            for (plugin, directory) in self.plugins.iter().zip(directories) {
                stage.enter(format!("{} on_load", plugin.id));
                let loaded = unsafe { loader.register(&plugin.id, directory, (plugin.entry)()) };
                if let Err(reason) = loaded {
                    failed = Some(format!("{}: {reason}", plugin.id));
                    break;
                }
            }
            loader.freeze()
        };
        if let Some(hooks) = &mut hooks {
            hooks.observe_events(move |kind, cancelled| {
                events
                    .lock()
                    .unwrap()
                    .push(EventOutcome { kind, cancelled });
            });
        }
        if let Some(error) = failed {
            // 已经装上的也要正常关掉。 / Those already loaded still shut down in order.
            if hooks.is_some() {
                drop(PluginHarness::new(hooks, false));
            }
            return Err(error);
        }
        let kept = hooks.clone();
        stage.enter(String::new());
        *stage.hooks.lock().unwrap_or_else(PoisonError::into_inner) = kept.clone();
        let harness = self.harness(hooks, save, admin)?;
        Ok(Opened {
            core: Core::new(harness, self.strict()),
            hooks: kept,
            report,
        })
    }

    fn harness(
        &self,
        hooks: Option<HookTable>,
        save: PathBuf,
        admin: Option<AdminSnapshot>,
    ) -> Result<PluginHarness, String> {
        let (islands, island_threads) = (self.mode.multi_island(), self.mode.island_threads());
        let tailored =
            self.game_mode.is_some() || self.seed.is_some() || self.view_distance.is_some();
        if !self.strict() && !tailored {
            return Ok(PluginHarness::with_island_threads(
                hooks,
                islands,
                island_threads,
            ));
        }
        PluginHarness::open(Setup {
            hooks,
            islands,
            island_threads,
            seed: self.seed.unwrap_or_default(),
            view_distance: self.view_distance.unwrap_or(2),
            game_mode: self.game_mode.unwrap_or_default().wire(),
            save,
            admin,
            // 岛先被宿主判死的话，说的就不是哪个插件卡住了。
            // Should the host give up on the island first, nobody would name the plugin.
            island_dead_timeout: self.hang_limit * 4,
        })
    }

    pub(crate) fn hang_limit_value(&self) -> Duration {
        self.hang_limit
    }

    pub(crate) fn plugin_ids(&self) -> impl Iterator<Item = &str> {
        self.plugins.iter().map(|plugin| plugin.id.as_str())
    }
}

impl StaticPlugin {
    fn prepare(&self, directory: &Path) -> std::io::Result<()> {
        if self.checked && self.directory.is_none() {
            std::fs::create_dir_all(directory)?;
        }
        for (name, contents) in &self.files {
            let path = directory.join(name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, contents)?;
        }
        Ok(())
    }
}

/// 把日志接在错误后面，原因常常在那里：插件自己说的，和宿主记的哪次调用没做成。
/// Append the log, which is often where the reason is: what the plugin said and which call the
/// host saw fail.
fn with_logs(error: String, sink: &logs::Sink) -> String {
    let lines = sink.lock().unwrap_or_else(PoisonError::into_inner);
    lines.iter().fold(error, |mut text, line| {
        text.push_str("; log ");
        text.push_str(&line.to_string());
        text
    })
}
