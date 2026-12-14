//! 包的仓库：发现可用的包，维护选中的顺序（官方 `PackRepository` 加
//! `MinecraftServer.configurePackRepository`）。
//!
//! The pack repository: discovers available packs and keeps the selected order (official
//! `PackRepository` plus `MinecraftServer.configurePackRepository`).

use std::{
    collections::BTreeMap,
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde_json::json;
use tracing::{info, warn};

use crate::{
    archive::Archive,
    directory::Directory,
    format::Compatibility,
    meta::{self, PackMeta},
};

/// 内置包的 id。
///
/// The id of the built-in pack.
pub const VANILLA: &str = "vanilla";

/// Bamboo 开着的 feature flag：只有 `FeatureFlags.DEFAULT_FLAGS`。
///
/// The feature flags Bamboo has enabled: only `FeatureFlags.DEFAULT_FLAGS`.
pub const ENABLED_FEATURES: &[&str] = &["minecraft:vanilla"];

/// 官方 `PackSource`。Bamboo 没有内置 feature 包，所以没有 `FEATURE`。
///
/// Official `PackSource`. Bamboo has no built-in feature packs, hence no `FEATURE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackSource {
    BuiltIn,
    World,
    /// 服务端插件附带的包。 / A pack supplied by a server plugin.
    Plugin,
}

impl PackSource {
    /// `pack.source.*` 的翻译键（官方 `PackSource.decorateWithSource`）。
    ///
    /// The `pack.source.*` translation key (official `PackSource.decorateWithSource`).
    pub fn translation_key(self) -> &'static str {
        match self {
            Self::BuiltIn => "pack.source.builtin",
            Self::World => "pack.source.world",
            Self::Plugin => "pack.source.server",
        }
    }
}

/// 一个可用的包（官方 `Pack`）。
///
/// One available pack (official `Pack`).
#[derive(Debug, Clone)]
pub struct Pack {
    pub id: String,
    /// 标题：世界包是文件名，内置包是翻译键。
    ///
    /// The title: the file name for world packs, a translation key for the built-in one.
    pub title: String,
    pub source: PackSource,
    pub meta: PackMeta,
}

impl Pack {
    /// 这个包要求的 feature flag 是不是都开着。
    ///
    /// Whether every feature flag this pack requests is enabled.
    pub fn features_enabled(&self) -> bool {
        self.missing_features().is_empty()
    }

    /// 没开的 feature flag（官方 `FeatureFlags.printMissingFlags` 的内容）。
    ///
    /// The requested flags that are not enabled (what official
    /// `FeatureFlags.printMissingFlags` prints).
    pub fn missing_features(&self) -> Vec<&str> {
        self.meta
            .features
            .iter()
            .map(String::as_str)
            .filter(|flag| !ENABLED_FEATURES.contains(flag))
            .collect()
    }

    fn vanilla() -> Self {
        Self {
            id: VANILLA.to_owned(),
            title: "dataPack.vanilla.name".to_owned(),
            source: PackSource::BuiltIn,
            meta: PackMeta {
                description: json!({"translate": "dataPack.vanilla.description"}),
                compatibility: Compatibility::Compatible,
                features: ENABLED_FEATURES
                    .iter()
                    .map(|&flag| flag.to_owned())
                    .collect(),
                overlays: Vec::new(),
                filter: None,
                filter_error: None,
            },
        }
    }
}

/// 官方 `DataPackConfig`：`level.dat` 里的 `Enabled` / `Disabled`。
///
/// Official `DataPackConfig`: the `Enabled` / `Disabled` lists of `level.dat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackConfig {
    pub enabled: Vec<String>,
    pub disabled: Vec<String>,
}

impl Default for PackConfig {
    /// `DataPackConfig.DEFAULT`。
    fn default() -> Self {
        Self {
            enabled: vec![VANILLA.to_owned()],
            disabled: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub(crate) enum PackFiles {
    Directory(Arc<Directory>),
    Archive(Arc<Archive>),
}

/// 一次发现打开的文件，构建候选后即可关闭。
/// Files opened by one discovery pass, released after the candidate is built.
#[derive(Debug, Default)]
pub struct Sources {
    pub(crate) files: BTreeMap<String, PackFiles>,
    errors: BTreeMap<String, String>,
    folder_error: Option<String>,
}

impl Sources {
    /// 检查本次请求涉及的发现错误。已禁用包的错误不阻止其他包加载。
    /// Report discovery errors for this request. Disabled packs do not prevent loading.
    pub fn validate(&self, requested: impl Fn(&str) -> bool) -> io::Result<()> {
        if let Some(error) = &self.folder_error {
            return Err(io::Error::other(error.clone()));
        }
        for (pack, reason) in &self.errors {
            if requested(pack) {
                return Err(io::Error::other(format!("{pack}: {reason}")));
            }
        }
        Ok(())
    }
}

/// 官方 `PackRepository`。
///
/// Official `PackRepository`.
#[derive(Debug, Clone)]
pub struct Repository {
    /// 世界目录下的 `datapacks`；`None` 表示不读盘（测试、不存档的世界）。
    ///
    /// The world's `datapacks` directory; `None` means no disk (tests, unsaved worlds).
    folder: Option<PathBuf>,
    plugin_folders: Vec<(String, PathBuf)>,
    available: BTreeMap<String, Pack>,
    selected: Vec<String>,
    discovery: u64,
}

impl Repository {
    pub fn new(folder: Option<PathBuf>) -> Self {
        Self {
            folder,
            plugin_folders: Vec::new(),
            available: BTreeMap::from([(VANILLA.to_owned(), Pack::vanilla())]),
            selected: Vec::new(),
            discovery: 0,
        }
    }

    /// 替换下一次发现要读取的插件目录。 / Replace plugin directories used by the next scan.
    pub fn set_plugin_folders(&mut self, folders: Vec<(String, PathBuf)>) {
        self.plugin_folders = folders;
    }

    /// 在本世界写入新包，等待下次发现时加入仓库。
    /// Write a new world pack for the next repository discovery.
    pub fn create_pack(
        &mut self,
        name: &str,
        description: &serde_json::Value,
    ) -> Result<(), crate::create::CreateError> {
        crate::create::write(self.folder.as_deref(), name, description)
    }

    /// 后台加载发出时的目录版本。
    /// Directory revision when the background load starts.
    pub fn discovery(&self) -> u64 {
        self.discovery
    }

    /// 列包可能在加载期间刷新了目录。保留较新的扫描，只接收选中顺序和变动的插件来源。
    /// Preserve newer listings while committing the selection and any plugin source changes.
    pub fn accept_scan(&mut self, scanned: Self, discovery: u64) {
        if self.discovery == discovery {
            *self = scanned;
        } else {
            if self.plugin_folders != scanned.plugin_folders {
                for source in &self.plugin_folders {
                    if !scanned.plugin_folders.contains(source) {
                        self.available.remove(&format!("plugin/{}", source.0));
                    }
                }
                for source in &scanned.plugin_folders {
                    if !self.plugin_folders.contains(source) {
                        let id = format!("plugin/{}", source.0);
                        if let Some(pack) = scanned.pack(&id) {
                            self.available.insert(id, pack.clone());
                        }
                    }
                }
                self.plugin_folders = scanned.plugin_folders;
            }
            self.set_selected(&scanned.selected);
        }
    }

    /// 官方 `PackRepository.reload`：重新发现，选中的里留下还在的。
    ///
    /// Official `PackRepository.reload`: rediscover and keep the selected packs that
    /// still exist.
    pub fn reload(&mut self) -> Sources {
        let mut available = BTreeMap::from([(VANILLA.to_owned(), Pack::vanilla())]);
        let mut sources = Sources::default();
        if let Some(folder) = &self.folder
            && let Err(error) = discover(folder, &mut available, &mut sources)
        {
            sources.folder_error = Some(format!("{}: {error}", folder.display()));
        }
        for (name, path) in &self.plugin_folders {
            let files = match Directory::existing_folder(path) {
                Ok(dir) => Ok(Some(PackFiles::Directory(Arc::new(dir)))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => Err(e),
            };
            discover_pack(
                format!("plugin/{name}"),
                name,
                PackSource::Plugin,
                files,
                &mut available,
                &mut sources,
            );
        }
        self.discovery = self.discovery.wrapping_add(1);
        self.available = available;
        self.selected.retain(|id| self.available.contains_key(id));
        sources
    }

    /// 官方 `MinecraftServer.configurePackRepository`（非初始化、非安全模式）：开服时按
    /// `level.dat` 的配置定选中表，返回要写回去的配置。
    ///
    /// Official `MinecraftServer.configurePackRepository` (not init mode, not safe mode):
    /// choose the selection from the `level.dat` config at startup and return the config
    /// to write back.
    pub fn configure(&mut self, config: &PackConfig) -> (PackConfig, Sources) {
        let sources = self.reload();
        let mut selected: Vec<String> = Vec::new();
        for id in &config.enabled {
            if !self.available.contains_key(id) {
                warn!("Missing data pack {id}");
            } else if !selected.contains(id) {
                selected.push(id.clone());
            }
        }
        for pack in self.available.values() {
            if config.disabled.contains(&pack.id) {
                continue;
            }
            let chosen = selected.contains(&pack.id);
            // 两种来源的 `shouldAddAutomatically` 都是真。
            // `shouldAddAutomatically` is true for both sources.
            if !chosen {
                if pack.features_enabled() {
                    info!("Found new data pack {}, loading it automatically", pack.id);
                    self.add_discovered(&mut selected, pack);
                } else {
                    info!(
                        "Found new data pack {}, but can't load it due to missing features {}",
                        pack.id,
                        pack.missing_features().join(", ")
                    );
                }
            } else if !pack.features_enabled() {
                warn!(
                    "Pack {} requires features {} that are not enabled for this world, disabling pack.",
                    pack.id,
                    pack.missing_features().join(", ")
                );
                selected.retain(|id| id != &pack.id);
            }
        }
        if selected.is_empty() {
            info!("No datapacks selected, forcing vanilla");
            selected.push(VANILLA.to_owned());
        }
        self.selected = selected;
        (self.config(), sources)
    }

    /// 官方 `ReloadCommand.discoverNewPacks`：重新发现，返回「当前选中的，加上新出现且
    /// 不在 `disabled` 里的」。不改选中表，等加载成功再 [`Self::set_selected`]。
    ///
    /// Official `ReloadCommand.discoverNewPacks`: rediscover and return the current
    /// selection plus new packs that are not in `disabled`. The selection itself changes
    /// only in [`Self::set_selected`], once the load has succeeded.
    pub fn discover_new(&mut self, disabled: &[String]) -> (Vec<String>, Sources) {
        let sources = self.reload();
        let mut selected = self.selected.clone();
        for pack in self.available.values() {
            if !disabled.contains(&pack.id) && !selected.contains(&pack.id) {
                self.add_discovered(&mut selected, pack);
            }
        }
        (selected, sources)
    }

    fn add_discovered(&self, selected: &mut Vec<String>, pack: &Pack) {
        if pack.source == PackSource::World
            && !self.plugin_folders.is_empty()
            && let Some(i) = selected.iter().position(|id| id.starts_with("plugin/"))
        {
            selected.insert(i, pack.id.clone());
        } else {
            selected.push(pack.id.clone());
        }
    }

    /// 官方 `PackRepository.setSelected`：只留下可用的。
    ///
    /// Official `PackRepository.setSelected`: only available packs are kept.
    pub fn set_selected(&mut self, ids: &[String]) {
        self.selected = ids
            .iter()
            .filter(|id| self.available.contains_key(*id))
            .cloned()
            .collect();
    }

    /// 官方 `MinecraftServer.getSelectedPacks(repository, true)`：没选中的都算禁用。
    ///
    /// Official `MinecraftServer.getSelectedPacks(repository, true)`: every unselected
    /// pack counts as disabled.
    pub fn config(&self) -> PackConfig {
        PackConfig {
            enabled: self.selected.clone(),
            disabled: self
                .available
                .keys()
                .filter(|id| !self.selected.contains(id))
                .cloned()
                .collect(),
        }
    }

    pub fn pack(&self, id: &str) -> Option<&Pack> {
        self.available.get(id)
    }

    pub fn is_selected(&self, id: &str) -> bool {
        self.selected.iter().any(|selected| selected == id)
    }

    /// 选中的包，优先级从低到高。
    ///
    /// The selected packs, lowest priority first.
    pub fn selected(&self) -> &[String] {
        &self.selected
    }

    pub fn selected_packs(&self) -> impl Iterator<Item = &Pack> {
        self.selected.iter().filter_map(|id| self.available.get(id))
    }

    /// 全部可用的包，按 id 排序（官方 `TreeMap`）。
    ///
    /// Every available pack, sorted by id (the official `TreeMap`).
    pub fn available(&self) -> impl Iterator<Item = &Pack> {
        self.available.values()
    }

    /// 官方 `Pack.Position.insert`（非反向）：`BOTTOM` 的内置包插到最前，`TOP` 的世界包
    /// 接在最后。没有固定位置的包，所以不用跳过谁。
    ///
    /// Official `Pack.Position.insert` (not reversed): the `BOTTOM` built-in pack goes
    /// first and `TOP` world packs go last. No pack has a fixed position to skip.
    pub fn default_position(&self, pack: &Pack, selected: &[String]) -> usize {
        match pack.source {
            PackSource::BuiltIn => 0,
            PackSource::World | PackSource::Plugin => selected.len(),
        }
    }

    /// 官方 `PackRepository.displayPackList`。
    ///
    /// Official `PackRepository.displayPackList`.
    pub fn display_selected(&self) -> String {
        self.selected_packs()
            .map(|pack| {
                let suffix = if pack.meta.compatibility.is_compatible() {
                    ""
                } else {
                    " (incompatible)"
                };
                format!("{}{suffix}", pack.id)
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// 官方 `FolderRepositorySource.loadPacks`：目录不存在就建；每个条目按
/// `PackDetector.detectPackResources` 判断。
///
/// Official `FolderRepositorySource.loadPacks`: create the folder when missing and judge
/// each entry like `PackDetector.detectPackResources`.
fn discover(
    folder: &Path,
    available: &mut BTreeMap<String, Pack>,
    sources: &mut Sources,
) -> io::Result<()> {
    let root = Directory::packs_folder(folder)?;
    for entry in root.0.entries()? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let kind = entry.file_type()?;
        let id = format!("file/{name}");
        let files = if kind.is_dir() {
            root.child(name)
                .map(|d| Some(PackFiles::Directory(Arc::new(d))))
        } else if kind.is_file() && name.ends_with(".zip") {
            root.file(name)
                .and_then(Archive::open)
                .map(|a| Some(PackFiles::Archive(Arc::new(a))))
        } else {
            Ok(None)
        };
        discover_pack(id, name, PackSource::World, files, available, sources);
    }
    Ok(())
}

fn discover_pack(
    id: String,
    name: &str,
    source: PackSource,
    files: io::Result<Option<PackFiles>>,
    available: &mut BTreeMap<String, Pack>,
    sources: &mut Sources,
) {
    let discovered = files.and_then(|files| {
        let Some(files) = files else {
            return Ok(None);
        };
        let metadata = match &files {
            PackFiles::Archive(zip) => {
                if zip
                    .entries()
                    .binary_search_by(|key| key.as_str().cmp(meta::FILE_NAME))
                    .is_err()
                {
                    return Ok(None);
                }
                zip.read(meta::FILE_NAME)
            }
            PackFiles::Directory(dir) => match dir.0.symlink_metadata(meta::FILE_NAME) {
                Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(None),
                Ok(meta) if !meta.is_file() => return Ok(None),
                Err(err) => return Err(err),
                Ok(_) => dir.read(meta::FILE_NAME),
            },
        }
        .map_err(|err| io::Error::new(err.kind(), format!("{}: {err}", meta::FILE_NAME)))?;
        let meta = meta::parse(&String::from_utf8_lossy(&metadata), &id)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, meta::FILE_NAME))?;
        Ok(Some((files, meta)))
    });
    match discovered {
        Ok(Some((files, meta))) => {
            sources.files.insert(id.clone(), files);
            available.insert(
                id.clone(),
                Pack {
                    id,
                    title: name.to_owned(),
                    source,
                    meta,
                },
            );
        }
        Ok(None) => info!("Found non-pack entry '{}', ignoring", name),
        Err(error) => {
            warn!("Failed to discover pack {id}: {error}");
            sources.errors.insert(id, error.to_string());
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 每个测试一个独立的临时目录，用完删掉。
    ///
    /// One private temporary directory per test, removed afterwards.
    pub(crate) struct Scratch(pub PathBuf);

    impl Scratch {
        pub(crate) fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "bamboo-datapack-{name}-{}-{:?}",
                std::process::id(),
                std::thread::current().id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("临时目录建得出来");
            Self(path)
        }

        pub(crate) fn write(&self, relative: &str, text: &str) {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().expect("有上级目录")).expect("目录建得出来");
            std::fs::write(path, text).expect("文件写得进去");
        }

        pub(crate) fn pack(&self, name: &str) {
            self.write(
                &format!("{name}/pack.mcmeta"),
                r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121}}"#,
            );
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|&id| id.to_owned()).collect()
    }

    #[test]
    fn a_new_world_selects_vanilla_then_world_packs_by_id() {
        let scratch = Scratch::new("new-world");
        scratch.pack("b");
        scratch.pack("a");
        scratch.write("notes.txt", "not a pack");
        scratch.write("empty/readme", "no pack.mcmeta");
        scratch.write("archive.zip", "");
        let mut repository = Repository::new(Some(scratch.0.clone()));
        let (config, _) = repository.configure(&PackConfig::default());
        assert_eq!(config.enabled, ids(&["vanilla", "file/a", "file/b"]));
        assert!(config.disabled.is_empty());
    }

    #[test]
    fn plugin_sources_follow_world_packs_and_respect_disable_and_removal() {
        let world = Scratch::new("plugin-world");
        let plugin = Scratch::new("plugin-source");
        world.pack("a");
        plugin.pack("datapack");
        let mut repo = Repository::new(Some(world.0.clone()));
        repo.set_plugin_folders(vec![("demo".into(), plugin.0.join("datapack"))]);
        let (config, _) = repo.configure(&PackConfig::default());
        assert_eq!(config.enabled, ids(&["vanilla", "file/a", "plugin/demo"]));
        assert_eq!(repo.pack("plugin/demo").unwrap().source, PackSource::Plugin);
        world.pack("b");
        assert_eq!(
            repo.discover_new(&[]).0,
            ids(&["vanilla", "file/a", "file/b", "plugin/demo"])
        );
        repo.set_selected(&ids(&["file/a", "vanilla"]));
        let (disabled, _) = repo.configure(&repo.config());
        assert!(disabled.disabled.contains(&"plugin/demo".into()));
        repo.set_plugin_folders(Vec::new());
        let (removed, _) = repo.configure(&config);
        assert!(!removed.enabled.contains(&"plugin/demo".into()));
        assert!(repo.pack("plugin/demo").is_none());
    }

    #[test]
    fn listing_during_reload_keeps_new_world_files_and_switches_plugin_sources_at_commit() {
        let world = Scratch::new("listed-world");
        let plugins = Scratch::new("listed-plugins");
        plugins.pack("old");
        plugins.pack("new");
        let mut repo = Repository::new(Some(world.0.clone()));
        repo.set_plugin_folders(vec![("old".into(), plugins.0.join("old"))]);
        repo.configure(&PackConfig::default());
        let revision = repo.discovery();
        let mut loaded = repo.clone();
        loaded.set_plugin_folders(vec![("new".into(), plugins.0.join("new"))]);
        let (selection, _) = loaded.discover_new(&[]);
        loaded.set_selected(&selection);
        world.pack("late");
        repo.reload();
        assert!(repo.is_selected("plugin/old"));
        repo.accept_scan(loaded, revision);
        assert_eq!(repo.selected(), ids(&["vanilla", "plugin/new"]));
        assert!(repo.pack("plugin/old").is_none());
        assert!(repo.pack("file/late").is_some());
        repo.reload();
        assert!(repo.is_selected("plugin/new"));
        assert!(repo.pack("plugin/old").is_none());
    }

    #[test]
    fn saved_order_wins_and_disabled_packs_stay_off() {
        let scratch = Scratch::new("saved-order");
        for name in ["a", "b", "c"] {
            scratch.pack(name);
        }
        let mut repository = Repository::new(Some(scratch.0.clone()));
        let saved = PackConfig {
            enabled: ids(&["file/b", "file/gone", "vanilla"]),
            disabled: ids(&["file/c"]),
        };
        let (config, _) = repository.configure(&saved);
        // `file/a` 是新出现的，接在最后；`file/gone` 不在了；`file/c` 仍然禁用。
        // `file/a` is new and goes last; `file/gone` is missing; `file/c` stays disabled.
        assert_eq!(config.enabled, ids(&["file/b", "vanilla", "file/a"]));
        assert_eq!(config.disabled, ids(&["file/c"]));
    }

    #[test]
    fn disabling_everything_forces_vanilla() {
        let mut repository = Repository::new(None);
        let (config, _) = repository.configure(&PackConfig {
            enabled: Vec::new(),
            disabled: ids(&["vanilla"]),
        });
        assert_eq!(config.enabled, ids(&["vanilla"]));
    }

    #[test]
    fn reload_command_adds_packs_that_appeared_and_are_not_disabled() {
        let scratch = Scratch::new("discover-new");
        scratch.pack("a");
        let mut repository = Repository::new(Some(scratch.0.clone()));
        repository.configure(&PackConfig::default());
        scratch.pack("b");
        scratch.pack("c");
        let (next, _) = repository.discover_new(&ids(&["file/c"]));
        assert_eq!(next, ids(&["vanilla", "file/a", "file/b"]));
        // 选中表要等加载成功才换。
        // The selection changes only after a successful load.
        assert_eq!(repository.selected(), ids(&["vanilla", "file/a"]));
        repository.set_selected(&next);
        assert_eq!(repository.config().disabled, ids(&["file/c"]));
    }

    #[test]
    fn packs_requesting_other_features_are_not_selected() {
        let scratch = Scratch::new("features");
        scratch.write(
            "a/pack.mcmeta",
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121},
                "features": {"enabled": ["minecraft:trade_rebalance"]}}"#,
        );
        let mut repository = Repository::new(Some(scratch.0.clone()));
        let (config, _) = repository.configure(&PackConfig::default());
        assert_eq!(config.enabled, ids(&["vanilla"]));
        assert_eq!(config.disabled, ids(&["file/a"]));
        let pack = repository.pack("file/a").expect("包在仓库里");
        assert_eq!(pack.missing_features(), ["minecraft:trade_rebalance"]);
    }
}
