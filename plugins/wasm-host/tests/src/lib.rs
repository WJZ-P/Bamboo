//! 端到端测试的公共部分：构建宿主库和 guest，装进一个临时的 `plugins/` 目录，再让测试世界
//! 走服务端启动时的同一条发现和装载路径把它们装起来。
//!
//! Shared end-to-end test support: build the host library and the guests, install them into
//! a temporary `plugins/` directory, and let the test world load them through the discovery
//! and loading path the server uses at startup.
use bamboo_plugin_test::{Mode, World};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, MutexGuard, OnceLock},
};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn library_name(id: &str) -> String {
    format!(
        "{}{id}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// 在 `directory` 里跑一次 `cargo build`，返回它产出的全部文件。
/// Run `cargo build` in `directory` and return every file it produced.
fn build(directory: &Path, arguments: &[&str]) -> Vec<PathBuf> {
    let output = Command::new(env!("CARGO"))
        .current_dir(directory)
        .args(["build", "--locked"])
        .args(arguments)
        .arg("--message-format=json")
        // 嵌套的构建用自己的目标平台和参数。 / The nested build picks its own target and flags.
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .output()
        .expect("run cargo");
    assert!(
        output.status.success(),
        "cargo build {arguments:?} failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("cargo output is UTF-8")
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .flat_map(|message| {
            message["filenames"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|file| file.as_str().map(PathBuf::from))
        })
        .collect()
}

fn named(files: &[PathBuf], name: &str) -> PathBuf {
    files
        .iter()
        .find(|file| file.file_name().is_some_and(|found| found == name))
        .unwrap_or_else(|| panic!("the build did not produce {name}"))
        .clone()
}

/// 宿主的动态库，发行构建。 / The host dynamic library, built in release mode.
pub fn host_library() -> &'static Path {
    static LIBRARY: OnceLock<PathBuf> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        let files = build(&workspace(), &["--release", "-p", "bamboo-wasm-host"]);
        named(&files, &library_name("wasm_host"))
    })
}

/// 一个示例或测试用 guest 的组件文件。 / The component file of an example or fixture guest.
pub fn guest(name: &str) -> PathBuf {
    static GUESTS: OnceLock<Vec<PathBuf>> = OnceLock::new();
    let files = GUESTS.get_or_init(|| {
        build(
            &workspace(),
            &[
                "--release",
                "-p",
                "bamboo-wasm-examples",
                "--lib",
                "--examples",
                "--target",
                "wasm32-wasip2",
            ],
        )
    });
    named(files, &format!("{name}.wasm"))
}

/// 原生示例插件 `guard` 的动态库。 / The dynamic library of the native example plugin `guard`.
pub fn native_guard() -> &'static Path {
    static LIBRARY: OnceLock<PathBuf> = OnceLock::new();
    LIBRARY.get_or_init(|| {
        let example = workspace().join("../../tools/mc-bamboo-plugin-example");
        let files = build(&example, &[]);
        named(&files, &library_name("guard"))
    })
}

/// 一个临时的服务端 `plugins/` 目录。 / A temporary server `plugins/` directory.
pub struct Plugins {
    root: tempfile::TempDir,
}

impl Default for Plugins {
    fn default() -> Self {
        Self::new()
    }
}

impl Plugins {
    /// 建目录并装上 `wasm_host`。 / Create the directory and install `wasm_host`.
    pub fn new() -> Self {
        let plugins = Self {
            root: tempfile::tempdir().expect("temporary directory"),
        };
        plugins.native(
            "wasm_host",
            host_library(),
            include_str!("../../host/plugin.toml"),
        );
        fs::create_dir_all(plugins.guests()).expect("guest directory");
        plugins
    }

    /// `plugins/` 目录本身。 / The `plugins/` directory itself.
    pub fn path(&self) -> PathBuf {
        self.root.path().join("plugins")
    }

    /// 一个世界目录，组件要留住的数据存在里面。 / A world directory for what components keep.
    pub fn save(&self) -> PathBuf {
        self.root.path().join("world")
    }

    /// 装一个用以前的 SDK 编好、原样留着的组件。
    /// Install a component built with an earlier SDK and kept as it was.
    pub fn sample(&self, version: &str, name: &str, config: &str) -> &Self {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("samples")
            .join(version);
        let component = format!("{name}.wasm");
        fs::copy(sample.join(&component), self.guests().join(component)).expect("copy the sample");
        fs::write(self.guests().join(format!("{name}.toml")), config).expect("write the config");
        self
    }

    fn guests(&self) -> PathBuf {
        self.path().join("wasm_host").join("plugins")
    }

    /// 装一个原生插件。 / Install a native plugin.
    pub fn native(&self, id: &str, library: &Path, manifest: &str) -> PathBuf {
        let directory = self.path().join(id);
        let platform = directory.join("lib").join(mc_bamboo_plugin::TARGET);
        fs::create_dir_all(&platform).expect("library directory");
        fs::copy(library, platform.join(library_name(id))).expect("copy the library");
        fs::write(directory.join("plugin.toml"), manifest).expect("write the manifest");
        directory
    }

    /// 装一个 guest，可以带一份配置。 / Install a guest, optionally with a configuration.
    pub fn guest(&self, name: &str, config: Option<&str>) -> &Self {
        self.guest_as(name, name, config)
    }

    /// 把组件 `name` 以另一个文件名装进去。 / Install component `name` under another file name.
    pub fn guest_as(&self, name: &str, file: &str, config: Option<&str>) -> &Self {
        let directory = self.guests();
        fs::copy(guest(name), directory.join(format!("{file}.wasm"))).expect("copy the guest");
        if let Some(config) = config {
            fs::write(directory.join(format!("{file}.toml")), config).expect("write the config");
        }
        self
    }

    /// 用这个目录里的插件打开一个测试世界。 / Open a test world with this directory's plugins.
    pub fn world(&self, mode: Mode) -> World {
        self.open(World::builder().mode(mode))
    }

    /// 同 [`Self::world`]，但是会存盘：人走了有存档，区块卸载了在盘上。新玩家是生存模式。
    /// As [`Self::world`] but saved: people who leave have a save and unloaded chunks are on disk.
    /// New players are in survival.
    pub fn saved_world(&self, mode: Mode) -> World {
        self.open(World::builder().mode(mode).view_distance(2))
    }

    fn open(&self, mut builder: bamboo_plugin_test::WorldBuilder) -> World {
        unsafe { builder.plugin_directory(self.path()) };
        builder.build().expect("open the test world")
    }
}

/// 同一时间只开一个测试世界：各世界共用进程里的原生插件线程状态。
/// One test world at a time: worlds share the process-wide native plugin thread state.
pub fn one_world() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `wasm_host` 报告的统计。 / The statistics `wasm_host` reports.
pub fn host_stats(world: &World) -> serde_json::Value {
    let plugins = world.plugins();
    let host = plugins
        .iter()
        .find(|plugin| plugin.id == "wasm_host")
        .expect("wasm_host is listed");
    serde_json::from_str(&host.stats).expect("statistics are JSON")
}

/// 统计里一个 guest 的那一项。 / One guest's entry in the statistics.
pub fn guest_stats(world: &World, id: &str) -> serde_json::Value {
    host_stats(world)["guests"]
        .as_array()
        .and_then(|guests| guests.iter().find(|guest| guest["id"] == id))
        .unwrap_or_else(|| panic!("guest {id} is not loaded"))
        .clone()
}

/// 取走一名玩家收到的系统消息的纯文本。 / Drain the plain text of a player's system messages.
pub fn messages(world: &mut World, player: bamboo_plugin_test::Player) -> Vec<String> {
    world
        .take_output(player)
        .into_iter()
        .filter_map(|output| match output {
            bamboo_plugin_test::Output::SystemMessage { text, .. } => {
                text.literal().map(str::to_owned)
            }
            _ => None,
        })
        .collect()
}

/// 这个 guest 是否装上了。 / Whether this guest is loaded.
pub fn loaded(world: &World, id: &str) -> bool {
    host_stats(world)["guests"]
        .as_array()
        .is_some_and(|guests| {
            guests
                .iter()
                .any(|guest| guest["id"] == id && guest["state"] != "failed")
        })
}

/// 执行一条命令，推进两刻，返回玩家收到的消息。 / Run a command, tick twice, return the messages.
pub fn run(world: &mut World, player: bamboo_plugin_test::Player, command: &str) -> Vec<String> {
    messages(world, player);
    assert!(world.command(player, command), "{command}");
    world.tick(2);
    messages(world, player)
}

/// 推进到玩家收到 `text`，最多 `ticks` 刻。 / Tick until the player gets `text`, up to `ticks`.
pub fn expect(world: &mut World, player: bamboo_plugin_test::Player, text: &str, ticks: usize) {
    let mut seen = Vec::new();
    for _ in 0..ticks {
        seen.extend(messages(world, player));
        if seen.iter().any(|line| line == text) {
            return;
        }
        // 站着不动也要一直报落地，不然会当成浮空被踢。
        // Keep reporting the ground, or the player is kicked for floating.
        if let Some(at) = world.position(player) {
            world.move_player(player, at, true);
        }
        world.tick(1);
    }
    panic!(
        "no {text:?} within {ticks} ticks, got {seen:?}, log {:?}",
        logs()
    );
}

static LOGS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 插件写的日志，每行前面是级别。第一次调用起开始收，返回之后清空。
/// Plugin log lines led by their level. Collected from the first call on, emptied by each.
pub fn logs() -> Vec<String> {
    static STARTED: OnceLock<()> = OnceLock::new();
    STARTED.get_or_init(|| {
        tracing::subscriber::set_global_default(Collector).expect("the only subscriber");
    });
    std::mem::take(&mut *LOGS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
}

struct Collector;

impl tracing::Subscriber for Collector {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target().starts_with("plugin::") || *metadata.level() <= tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Message(String);
        impl tracing::field::Visit for Message {
            fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
                if field.name() == "message" {
                    self.0.push_str(value);
                }
            }
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 += &format!("{value:?}");
                }
            }
        }
        let mut message = Message(format!("{} ", event.metadata().level()));
        event.record(&mut message);
        LOGS.lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(message.0);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}
