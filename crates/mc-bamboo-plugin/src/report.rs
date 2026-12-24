//! 已发现插件的状态快照，供控制台和桌面端查询。 / Status snapshots of discovered plugins.
use std::{fmt::Write, path::PathBuf, sync::Arc};

use crate::{Plugin, facts::PluginFacts, manifest::Manifest, manifest::package, words};

/// 插件从哪里来。 / Where a plugin was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginSource {
    /// `plugins/<id>/` 散装目录。 / A loose `plugins/<id>/` directory.
    Directory {
        /// 目录的绝对路径。 / Absolute directory path.
        path: PathBuf,
    },
    /// `plugins/` 下的 zip，库按编译目标从包里选。 / A zip whose library is chosen by target.
    Archive {
        /// 压缩包的绝对路径。 / Absolute archive path.
        path: PathBuf,
        /// 选中的目标三元组。 / The selected target triple.
        target: &'static str,
    },
}

impl PluginSource {
    /// 目录或压缩包的路径。 / The directory or archive path.
    pub fn path(&self) -> &std::path::Path {
        match self {
            Self::Directory { path } | Self::Archive { path, .. } => path,
        }
    }
}

/// 相对 `plugins/` 的名字，同一个 id 的几份、读不出 id 的坏包靠它区分。
/// The name under `plugins/`, which tells packages of one id and unreadable ones apart.
pub(crate) fn file_name(path: &std::path::Path) -> String {
    path.file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned())
}

/// 没有装上的原因分类。 / Why a plugin was not loaded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    /// `plugin.toml` 读不了、格式错，或散装目录名和 id 不符。 / Unreadable or invalid manifest.
    Manifest,
    /// 同一个 id 已经用了版本更高的一份，或者几份版本一样分不出用哪份。
    /// A newer package of the same id is used, or several of one version leave no choice.
    DuplicateId,
    /// 清单或描述符的 ABI 版本和宿主不符。 / Manifest or descriptor ABI mismatch.
    Abi,
    /// 没有当前平台的库。 / No library for the host target.
    MissingLibrary,
    /// 缺必需依赖、版本不符，或必需依赖本身没装上。 / Missing, incompatible or failed dependency.
    Dependency,
    /// 依赖成环。 / Part of a dependency cycle.
    Cycle,
    /// 库打不开、入口缺失或 `on_load` 失败。 / The library or `on_load` failed.
    LoadFailed,
    /// 服主关掉的：`plugins/<id>.off`。 / Turned off by the owner with `plugins/<id>.off`.
    TurnedOff,
}

/// 插件现在的状态。 / Current plugin state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginState {
    /// 已装载，没有被禁用。 / Loaded and not disabled.
    Enabled,
    /// 回调 panic，或 `on_enable` 没成功，被停用。
    /// Disabled after a panicking callback or a failed `on_enable`.
    Disabled {
        /// 哪个回调、返回了什么。 / The failing callback and its status.
        reason: String,
    },
    /// 被跳过，没有装载。 / Skipped without loading.
    Skipped {
        /// 原因分类。 / Reason category.
        reason: SkipReason,
        /// 具体说明。 / Details.
        detail: String,
    },
    /// 只读扫描的结果：清单可用，启动时会尝试装载。 / Scan only: will be tried on start.
    Ready,
}

impl PluginState {
    /// 没装上的话，是哪一类原因。 / The kind of reason, when it was not loaded.
    pub fn skipped(&self) -> Option<SkipReason> {
        match self {
            Self::Skipped { reason, .. } => Some(*reason),
            _ => None,
        }
    }
}

/// A declared requirement, including optional plugins not installed on this host.
/// The resolver, rather than the UI, decides ordering and compatibility.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PluginDependency {
    pub id: String,
    /// Normalized semver requirement; this is not the installed version.
    pub requirement: String,
    pub optional: bool,
}

/// 一个插件的快照。 / One plugin's snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginInfo {
    /// 清单里的 id；清单读不了时是目录名或包名。 / Manifest id, or the file name.
    pub id: String,
    /// 显示名。 / Display name.
    pub name: String,
    /// 版本。 / Version.
    pub version: String,
    /// 描述。 / Description.
    pub description: String,
    /// 作者。 / Authors.
    pub authors: Vec<String>,
    /// Required first, then optional, in plugin ID order within each group.
    pub dependencies: Vec<PluginDependency>,
    /// 装上的插件是描述符的「主.小」，否则是清单的主版本；未知时为空。
    /// `major.minor` from the descriptor when loaded, else the manifest major, or empty.
    pub abi: String,
    /// 来源。 / Source.
    pub source: PluginSource,
    /// 状态。 / State.
    pub state: PluginState,
    /// 没装上的具体情况，给界面拼句子用。 / Why it did not load, for a front end to word.
    pub facts: Option<PluginFacts>,
    /// 包里有哪些平台的库。 / The targets it has libraries for.
    pub targets: Vec<String>,
    /// 程序那一部分内容的 SHA-256，配置和数据不算；读不了时为空。拿它认出换过没有。
    /// SHA-256 of the program part, without config and data; empty when unreadable. It tells
    /// whether the plugin was replaced.
    pub digest: String,
    /// 登记的根命令。 / Registered root commands.
    pub commands: Vec<String>,
    /// 登记的权限节点。 / Registered permission nodes.
    pub permissions: Vec<String>,
    /// 登记的插件消息通道。 / Registered plugin message channels.
    pub channels: Vec<String>,
    /// 随插件的数据包 id（`plugin/<id>`）；包里没有 `datapack/` 时为 `None`。
    /// The bundled data pack id (`plugin/<id>`), or `None` without a `datapack/`.
    pub datapack: Option<String>,
    /// 回调累计耗时的估算（纳秒，不含嵌套进别的插件的时间，不含 `run_async` 任务）：每种
    /// 回调每 [`crate::TIMING_SAMPLE`] 次抽一次计时，按抽到的乘这个数估算。
    /// Estimated cumulative exclusive callback time, excluding `run_async` tasks: one
    /// callback of each kind in [`crate::TIMING_SAMPLE`] is timed and scaled up.
    pub callback_nanos: u64,
    /// 回调次数（不含 `run_async` 任务），精确值。 / Callbacks excluding async tasks, exact.
    pub callback_calls: u64,
    /// 回调返回错误的次数。这些只算那一次没做成，插件没有停用。`wasm_host` 的含各组件的。
    /// Callbacks that returned an error; each failed that call only. `wasm_host` includes its
    /// components.
    pub errors: u64,
    /// 最近记进日志的错误（哪个回调、什么状态），没有时为空。组件的写成「组件的插件编号 (次数): 错误」，
    /// 用分号隔开；停用的组件写的是停用的原因。
    /// The latest logged error, naming the callback and status, or empty. Those of components
    /// read `id (count): error`, separated by semicolons; a stopped one gives why it stopped.
    pub last_error: String,
    /// `wasm_host` 里停用了几个组件；别的插件总是 0。它们不单独列出来，数有问题的插件时要加上。
    /// How many components in `wasm_host` have stopped, 0 for any other plugin. They have no entry
    /// of their own and are to be added when counting plugins in trouble.
    pub stopped_components: usize,
    /// `run_async` 任务的耗时估算，抽样同上。 / Estimated `run_async` task time, sampled alike.
    pub async_nanos: u64,
    /// `run_async` 任务的次数，精确值。 / Number of `run_async` tasks run, exact.
    pub async_calls: u64,
    /// 插件自己报告的统计文本（约定用 JSON），见 [`crate::StatsFn`]；没有时为空。
    /// The plugin's self-reported statistics, JSON by convention, see [`crate::StatsFn`];
    /// empty when absent.
    pub stats: String,
}

impl PluginInfo {
    /// 相对 `plugins/` 的名字。 / Its name under `plugins/`.
    pub fn file(&self) -> String {
        file_name(self.source.path())
    }

    pub(crate) fn from_manifest(
        manifest: Option<&Manifest>,
        key: &str,
        source: PluginSource,
        state: PluginState,
    ) -> Self {
        Self {
            id: manifest.map_or_else(|| key.to_owned(), |m| m.id.clone()),
            name: manifest.map_or_else(String::new, |m| m.name.clone()),
            version: manifest.map_or_else(String::new, |m| m.version.to_string()),
            description: manifest.map_or_else(String::new, |m| m.description.clone()),
            authors: manifest.map_or_else(Vec::new, |m| m.authors.clone()),
            dependencies: manifest.map_or_else(Vec::new, Manifest::declared_dependencies),
            abi: manifest.map_or_else(String::new, |m| m.abi.to_string()),
            targets: package::targets(&source),
            digest: String::new(),
            facts: None,
            source,
            state,
            commands: Vec::new(),
            permissions: Vec::new(),
            channels: Vec::new(),
            datapack: None,
            callback_nanos: 0,
            callback_calls: 0,
            errors: 0,
            last_error: String::new(),
            stopped_components: 0,
            async_nanos: 0,
            async_calls: 0,
            stats: String::new(),
        }
    }

    /// 记下包里有没有随附的数据包。 / Note whether the package bundles a data pack.
    pub(crate) fn with_pack(mut self, has_pack: bool) -> Self {
        self.datapack = has_pack.then(|| format!("plugin/{}", self.id));
        self
    }
}

pub(crate) struct Entry {
    pub info: PluginInfo,
    pub live: Option<Arc<Plugin>>,
    /// 住在它里面的组件；只有 `wasm_host` 有。 / Components living in it; only `wasm_host` has any.
    pub components: Box<[Arc<Plugin>]>,
}

impl Entry {
    /// 自己的和各组件的错误次数，以及每一个最近的错误。组件不单独列出来，算在宿主名下。
    /// Its own errors plus its components', with the latest of each. Components have no entry of
    /// their own and count towards their host.
    ///
    /// 停用的组件至少算一次：崩掉的那一下不进错误计数。
    /// A stopped component counts once at least, as the crash itself is not among its errors.
    fn errors(&self, plugin: &Plugin) -> (u64, String) {
        let mut total = plugin.errors();
        let mut last = plugin.last_error();
        for component in &self.components {
            let stopped = component.disabled();
            let errors = component.errors().max(u64::from(stopped));
            if errors == 0 {
                continue;
            }
            let error = if stopped {
                component.failure().unwrap_or_default()
            } else {
                component.last_error()
            };
            total += errors;
            if !last.is_empty() {
                last.push_str("; ");
            }
            let _ = write!(last, "{} ({errors}): {error}", component.id());
        }
        (total, last)
    }
}

/// 一次发现的全部插件；装上的插件在查询时读取禁用位和计时。
/// Every plugin of one discovery; loaded ones read their flags and timings per query.
#[derive(Clone)]
pub struct Report {
    pub(crate) entries: Arc<[Entry]>,
    told: Arc<words::Told>,
}

impl Report {
    pub(crate) fn new(entries: Vec<Entry>, strays: Vec<words::Stray>) -> Self {
        Self {
            told: Arc::new(words::Told::new(&entries, strays)),
            entries: entries.into(),
        }
    }

    /// 见 [`crate::HookTable::rows`]，组件跟在宿主后面。
    /// See [`crate::HookTable::rows`]; components follow their host.
    pub(crate) fn rows(&self) -> Vec<words::Row> {
        words::rows(&self.entries, &self.told)
    }

    /// `plugins/` 里放错的东西。 / Things that do not belong in `plugins/`.
    pub fn strays(&self) -> &[words::Stray] {
        words::told_strays(&self.told)
    }

    /// 现在的快照：装上的按装载序在前，跳过的按 id 在后。
    /// The current snapshot: loaded plugins in load order, then skipped ones by id.
    pub fn snapshot(&self) -> Vec<PluginInfo> {
        self.entries
            .iter()
            .map(|entry| {
                let mut info = entry.info.clone();
                if let Some(plugin) = &entry.live {
                    if plugin.disabled() {
                        info.state = PluginState::Disabled {
                            reason: plugin.failure().unwrap_or_default(),
                        };
                    }
                    (info.callback_nanos, info.callback_calls) = plugin.timing();
                    (info.async_nanos, info.async_calls) = plugin.async_timing();
                    (info.errors, info.last_error) = entry.errors(plugin);
                    info.stopped_components =
                        entry.components.iter().filter(|c| c.disabled()).count();
                    info.stats = plugin.stats();
                }
                info
            })
            .collect()
    }

    /// 没装上的（服主自己关掉的不算）和装上以后停用的：id 和原因。组件也算，用它自己的插件编号；
    /// 第一项每个都不一样，再问也不变。
    /// Those that did not load, except turned off ones, and those that stopped since: id and
    /// reason. Components are among them under their own ids. The first item tells them all apart
    /// and stays the same between calls.
    pub fn failures(&self) -> impl Iterator<Item = ((usize, usize), &str, String)> {
        let stopped = |plugin: &Plugin| {
            plugin
                .disabled()
                .then(|| plugin.failure().unwrap_or_default())
        };
        self.entries
            .iter()
            .enumerate()
            .flat_map(move |(index, entry)| {
                let own = match (&entry.live, &entry.info.state) {
                    (Some(plugin), _) => stopped(plugin),
                    (None, PluginState::Skipped { reason, detail })
                        if *reason != SkipReason::TurnedOff =>
                    {
                        Some(detail.clone())
                    }
                    _ => None,
                };
                let own = own.map(|reason| ((index, 0), entry.info.id.as_str(), reason));
                let components = entry.components.iter().zip(1..);
                own.into_iter()
                    .chain(components.filter_map(move |(plugin, at)| {
                        Some(((index, at), plugin.id(), stopped(plugin)?))
                    }))
            })
    }

    /// 装上的插件和它们的回调累计用了多少纳秒，见 [`PluginInfo::callback_nanos`]。比整份快照便宜，
    /// 不用问插件。
    /// Loaded plugins and their total callback nanoseconds, see [`PluginInfo::callback_nanos`].
    /// Cheaper than a snapshot, and no plugin is asked.
    pub fn callback_nanos(&self) -> impl Iterator<Item = (&str, u64)> {
        let live = |entry: &'_ Entry| entry.live.as_ref().map(|plugin| plugin.timing().0);
        self.entries
            .iter()
            .filter_map(move |entry| Some((entry.info.id.as_str(), live(entry)?)))
    }

    /// 至少有一个插件装上了。 / Whether any plugin loaded.
    pub fn any_loaded(&self) -> bool {
        self.entries.iter().any(|entry| entry.live.is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::Status;

    /// 组件停了，宿主自己还好好的：快照、停用名单和 `/plugins` 都得说有一个停了。
    /// A component has stopped while its host is fine: the snapshot, the failures and `/plugins`
    /// all have to say that one stopped.
    #[test]
    fn a_stopped_component_shows_although_its_host_runs() {
        extern "C" fn fine() -> Status {
            Status::OK
        }
        let plugin =
            |id| crate::load_frame(id, ".", 0, fine, fine, None, 0, false, None, None).plugin;
        let path = PathBuf::from("wasm_host");
        let source = PluginSource::Directory { path };
        let components = [plugin("wasm.shop"), plugin("wasm.warps")];
        let report = Report::new(
            vec![Entry {
                info: PluginInfo::from_manifest(None, "wasm_host", source, PluginState::Enabled),
                live: Some(plugin("wasm_host")),
                components: components.clone().into(),
            }],
            Vec::new(),
        );
        let seen = || {
            let info = report.snapshot().remove(0);
            let (_, bad) = words::summary(&report.rows());
            (info.state, info.stopped_components, info.errors, bad)
        };
        assert_eq!(seen(), (PluginState::Enabled, 0, 0, false));
        assert_eq!(report.failures().count(), 0);

        components[1].stop("on_event", "the component stopped in on_event".to_owned());
        assert_eq!(seen(), (PluginState::Enabled, 1, 1, true));
        assert_eq!(
            report.snapshot()[0].last_error,
            "wasm.warps (1): the component stopped in on_event"
        );
        let warps = |failures: &[((usize, usize), &str, String)]| {
            failures.iter().find(|f| f.1 == "wasm.warps").map(|f| f.0)
        };
        let first: Vec<_> = report.failures().collect();
        assert_eq!(first.len(), 1);
        components[0].stop("on_event", String::new());
        let both: Vec<_> = report.failures().collect();
        assert_eq!(both.len(), 2);
        // 后来又停一个，先前那个还是同一个，不会再记一遍。
        // Another stopping later leaves the first one's key alone, so it is not told twice.
        assert_eq!(warps(&first), warps(&both));
        assert_ne!(both[0].0, both[1].0);
    }
}
