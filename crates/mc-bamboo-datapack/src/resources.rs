//! 在选中的包里按 `data/<命名空间>/<目录>/…` 查资源（官方
//! `MultiPackResourceManager` + `FallbackResourceManager` + `PathPackResources` +
//! `OverlayedPackResources`）。
//!
//! Resource lookup under `data/<namespace>/<directory>/…` across the selected packs
//! (official `MultiPackResourceManager`, `FallbackResourceManager`, `PathPackResources`
//! and `OverlayedPackResources`).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use tracing::{error, warn};

use crate::{ident, meta::Filter, repository::Pack};

/// 服务端数据的顶层目录（官方 `PackType.SERVER_DATA.getDirectory()`）。
///
/// The top directory of server data (official `PackType.SERVER_DATA.getDirectory()`).
const DATA_DIRECTORY: &str = "data";

/// 查到的一个资源。
///
/// One resource that was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resource {
    pub namespace: String,
    /// 命名空间下的完整路径，带目录前缀和扩展名，例如 `function/a/b.mcfunction`。
    ///
    /// The full path below the namespace, with the directory prefix and the extension,
    /// for example `function/a/b.mcfunction`.
    pub path: String,
    pub file: PathBuf,
    /// 提供它的包的 id。
    ///
    /// The id of the pack that provides it.
    pub pack: String,
}

impl Resource {
    /// 去掉目录前缀和扩展名以后的标识符（官方 `FileToIdConverter.fileToId`）。
    ///
    /// The identifier without the directory prefix and the extension (official
    /// `FileToIdConverter.fileToId`).
    pub fn id(&self, directory: &str, extension: &str) -> String {
        let inner = &self.path[directory.len() + 1..self.path.len() - extension.len()];
        format!("{}:{inner}", self.namespace)
    }

    pub fn read(&self) -> std::io::Result<Vec<u8>> {
        std::fs::read(&self.file)
    }
}

/// 一个打开的包：根目录的栈（适用的覆盖层倒序在前，包本体在最后）和它的过滤器。
///
/// One opened pack: its stack of roots (applicable overlays in reverse order first, the
/// pack itself last) and its filter.
#[derive(Debug, Clone)]
struct Opened {
    id: String,
    roots: Vec<PathBuf>,
    filter: Option<Filter>,
    namespaces: BTreeSet<String>,
}

/// 某个命名空间里的一层（官方 `FallbackResourceManager.PackEntry`）。
///
/// One layer of a namespace (official `FallbackResourceManager.PackEntry`).
#[derive(Debug, Clone, Copy)]
struct Layer {
    pack: usize,
    /// 这个包自己有没有这个命名空间；没有时这一层只起过滤作用。
    ///
    /// Whether the pack itself has the namespace; if not the layer only filters.
    provides: bool,
    filters: bool,
}

/// 官方 `MultiPackResourceManager`。
///
/// Official `MultiPackResourceManager`.
#[derive(Debug, Clone, Default)]
pub struct ResourceManager {
    packs: Vec<Opened>,
    namespaces: BTreeMap<String, Vec<Layer>>,
}

impl ResourceManager {
    /// `packs` 的优先级从低到高。没有根目录的包（内置包）不提供文件。
    ///
    /// `packs` is ordered lowest priority first. Packs without a root (the built-in one)
    /// provide no files.
    pub fn new<'a>(packs: impl IntoIterator<Item = &'a Pack>) -> Self {
        let packs: Vec<Opened> = packs.into_iter().filter_map(open).collect();
        let all: BTreeSet<&String> = packs.iter().flat_map(|pack| &pack.namespaces).collect();
        let mut namespaces: BTreeMap<String, Vec<Layer>> = BTreeMap::new();
        for (index, pack) in packs.iter().enumerate() {
            for &namespace in &all {
                let provides = pack.namespaces.contains(namespace);
                let filters = pack
                    .filter
                    .as_ref()
                    .is_some_and(|filter| filter.namespace_filtered(namespace));
                if provides || filters {
                    namespaces
                        .entry(namespace.clone())
                        .or_default()
                        .push(Layer {
                            pack: index,
                            provides,
                            filters,
                        });
                }
            }
        }
        Self { packs, namespaces }
    }

    /// 这一层是不是把 `path` 屏蔽掉了（只对排在它下面的包生效）。
    ///
    /// Whether this layer filters `path` (which only affects packs below it).
    fn filtered(&self, layer: Layer, path: &str) -> bool {
        layer.filters
            && self.packs[layer.pack]
                .filter
                .as_ref()
                .is_some_and(|filter| filter.path_filtered(path))
    }

    /// 最底层的内置资源会不会被已选包的过滤器屏蔽。
    /// Whether a selected pack hides a resource in the built-in bottom layer.
    pub fn hides_builtin(&self, namespace: &str, path: &str) -> bool {
        self.packs
            .iter()
            .filter_map(|pack| pack.filter.as_ref())
            .any(|filter| filter.namespace_filtered(namespace) && filter.path_filtered(path))
    }

    /// 官方 `listResources`：`directory` 下以 `extension` 结尾的每个资源取最上面一份。
    ///
    /// Official `listResources`: the topmost copy of every resource under `directory`
    /// that ends with `extension`.
    pub fn list(&self, directory: &str, extension: &str) -> Vec<Resource> {
        let mut out = Vec::new();
        for (namespace, layers) in &self.namespaces {
            let mut top: BTreeMap<String, Resource> = BTreeMap::new();
            for &layer in layers {
                top.retain(|path, _| !self.filtered(layer, path));
                if layer.provides {
                    for resource in self.list_pack(layer.pack, namespace, directory, extension) {
                        top.insert(resource.path.clone(), resource);
                    }
                }
            }
            out.extend(top.into_values());
        }
        out
    }

    /// 官方 `listResourceStacks`：每个资源在各包里的全部版本，自下而上。
    ///
    /// Official `listResourceStacks`: every copy of each resource across the packs, bottom
    /// to top.
    pub fn list_stacks(&self, directory: &str, extension: &str) -> Vec<Vec<Resource>> {
        let mut out = Vec::new();
        for (namespace, layers) in &self.namespaces {
            let mut found: BTreeMap<String, Vec<Resource>> = BTreeMap::new();
            for &layer in layers {
                for (path, stack) in &mut found {
                    if self.filtered(layer, path) {
                        stack.clear();
                    }
                }
                if layer.provides {
                    for resource in self.list_pack(layer.pack, namespace, directory, extension) {
                        found
                            .entry(resource.path.clone())
                            .or_default()
                            .push(resource);
                    }
                }
            }
            out.extend(found.into_values().filter(|stack| !stack.is_empty()));
        }
        out
    }

    /// 一个包里某个命名空间下的资源：覆盖层栈里靠前的优先（官方
    /// `OverlayedPackResources.listResources` 的 `putIfAbsent`）。
    ///
    /// One pack's resources in a namespace: earlier roots of the overlay stack win (the
    /// `putIfAbsent` of official `OverlayedPackResources.listResources`).
    fn list_pack(
        &self,
        pack: usize,
        namespace: &str,
        directory: &str,
        extension: &str,
    ) -> Vec<Resource> {
        let opened = &self.packs[pack];
        let mut found: BTreeMap<String, PathBuf> = BTreeMap::new();
        for root in &opened.roots {
            let base = root.join(DATA_DIRECTORY).join(namespace);
            let mut files = Vec::new();
            walk(&base.join(directory), &mut files);
            for file in files {
                let Some(path) = relative_path(&base, &file) else {
                    continue;
                };
                if path.ends_with(extension) {
                    found.entry(path).or_insert(file);
                }
            }
        }
        found
            .into_iter()
            .map(|(path, file)| Resource {
                namespace: namespace.to_owned(),
                path,
                file,
                pack: opened.id.clone(),
            })
            .collect()
    }
}

fn open(pack: &Pack) -> Option<Opened> {
    let root = pack.root.as_ref()?;
    // 官方 `OverlayedPackResources`：覆盖层倒过来排在前面，包本体垫底。
    // Official `OverlayedPackResources`: overlays reversed first, the pack itself last.
    let mut roots: Vec<PathBuf> = pack
        .meta
        .overlays
        .iter()
        .rev()
        .map(|overlay| root.join(overlay))
        .collect();
    roots.push(root.clone());
    let namespaces = roots.iter().flat_map(|root| namespaces_of(root)).collect();
    Some(Opened {
        id: pack.id.clone(),
        roots,
        filter: pack.meta.filter.clone(),
        namespaces,
    })
}

/// 官方 `PathPackResources.getNamespaces`：`data/` 下名字合法的目录。
///
/// Official `PathPackResources.getNamespaces`: validly named directories under `data/`.
fn namespaces_of(root: &Path) -> Vec<String> {
    let data = root.join(DATA_DIRECTORY);
    let Ok(entries) = std::fs::read_dir(&data) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !entry.path().is_dir() {
            warn!(
                "Non-directory entry {} found in namespace directory, rejecting",
                entry.path().display()
            );
        } else if ident::valid_namespace(&name) {
            out.push(name);
        } else {
            warn!(
                "Non [a-z0-9_.-] character in namespace {name} in pack directory {}, ignoring",
                data.display()
            );
        }
    }
    out
}

/// 递归收集普通文件（官方 `Files.find(…, isRegularFile)`，不跟随符号链接）。
///
/// Collect regular files recursively (official `Files.find(…, isRegularFile)`, which
/// does not follow symbolic links).
fn walk(directory: &Path, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => return,
        Err(error) => {
            error!("Failed to list path {}: {error}", directory.display());
            return;
        }
    };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            walk(&entry.path(), out);
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
}

/// `file` 相对命名空间目录的路径，用 `/` 连接；不是合法的标识符路径时丢掉
/// （官方 `Identifier.tryBuild` 返回空）。
///
/// The path of `file` relative to the namespace directory, joined with `/`; dropped when
/// it is not a valid identifier path (official `Identifier.tryBuild` returns null).
fn relative_path(base: &Path, file: &Path) -> Option<String> {
    let relative = file.strip_prefix(base).ok()?;
    let parts = relative
        .components()
        .map(|part| part.as_os_str().to_str())
        .collect::<Option<Vec<_>>>()?;
    let path = parts.join("/");
    ident::valid_path(&path).then_some(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{PackConfig, Repository, tests::Scratch};

    fn manager(scratch: &Scratch, order: &[&str]) -> ResourceManager {
        let mut repository = Repository::new(Some(scratch.0.clone()));
        repository.configure(&PackConfig::default());
        let ids: Vec<String> = order.iter().map(|name| format!("file/{name}")).collect();
        repository.set_selected(&ids);
        ResourceManager::new(repository.selected_packs())
    }

    fn summary(resources: &[Resource]) -> Vec<String> {
        resources
            .iter()
            .map(|resource| {
                format!(
                    "{}@{}",
                    resource.id("function", ".mcfunction"),
                    resource.pack
                )
            })
            .collect()
    }

    #[test]
    fn the_top_pack_wins_and_other_extensions_are_skipped() {
        let scratch = Scratch::new("top-wins");
        scratch.pack("low");
        scratch.pack("high");
        scratch.write("low/data/a/function/x.mcfunction", "say low");
        scratch.write("low/data/a/function/dir/y.mcfunction", "say low");
        scratch.write("low/data/a/function/readme.txt", "");
        scratch.write("low/data/a/function/Bad.mcfunction", "");
        scratch.write("low/data/BAD/function/x.mcfunction", "");
        scratch.write("high/data/a/function/x.mcfunction", "say high");
        scratch.write("high/data/b/function/z.mcfunction", "say high");
        let found = manager(&scratch, &["low", "high"]).list("function", ".mcfunction");
        assert_eq!(
            summary(&found),
            ["a:dir/y@file/low", "a:x@file/high", "b:z@file/high"]
        );
        let swapped = manager(&scratch, &["high", "low"]).list("function", ".mcfunction");
        assert_eq!(
            summary(&swapped),
            ["a:dir/y@file/low", "a:x@file/low", "b:z@file/high"]
        );
    }

    #[test]
    fn a_filter_hides_matching_files_of_lower_packs_only() {
        let scratch = Scratch::new("filter");
        scratch.pack("low");
        scratch.write(
            "high/pack.mcmeta",
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121},
                "filter": {"block": [{"namespace": "^a$", "path": "function/hide"}]}}"#,
        );
        scratch.write("low/data/a/function/hide_me.mcfunction", "");
        scratch.write("low/data/a/function/keep.mcfunction", "");
        scratch.write("low/data/b/function/hide_me.mcfunction", "");
        scratch.write("high/data/c/function/hide_own.mcfunction", "");
        let found = manager(&scratch, &["low", "high"]).list("function", ".mcfunction");
        assert_eq!(
            summary(&found),
            [
                "a:keep@file/low",
                "b:hide_me@file/low",
                "c:hide_own@file/high"
            ]
        );
        // 过滤器在下面时什么都挡不住。
        // A filter below hides nothing.
        let swapped = manager(&scratch, &["high", "low"]).list("function", ".mcfunction");
        assert_eq!(swapped.len(), 4);
    }

    #[test]
    fn later_overlays_win_over_earlier_ones_and_over_the_pack() {
        let scratch = Scratch::new("overlays");
        scratch.write(
            "p/pack.mcmeta",
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121},
                "overlays": {"entries": [
                    {"directory": "first", "min_format": 121, "max_format": 121},
                    {"directory": "second", "min_format": 121, "max_format": 121},
                    {"directory": "other", "min_format": 122, "max_format": 122}
                ]}}"#,
        );
        scratch.write("p/data/a/function/x.mcfunction", "base");
        scratch.write("p/data/a/function/only_base.mcfunction", "base");
        scratch.write("p/first/data/a/function/x.mcfunction", "first");
        scratch.write("p/first/data/a/function/y.mcfunction", "first");
        scratch.write("p/second/data/a/function/x.mcfunction", "second");
        scratch.write("p/other/data/a/function/x.mcfunction", "other");
        scratch.write("p/second/data/extra/function/z.mcfunction", "second");
        let found = manager(&scratch, &["p"]).list("function", ".mcfunction");
        let texts: Vec<(String, String)> = found
            .iter()
            .map(|resource| {
                let text = String::from_utf8(resource.read().expect("读得出来")).expect("是文本");
                (resource.id("function", ".mcfunction"), text)
            })
            .collect();
        let expected = [
            ("a:only_base", "base"),
            ("a:x", "second"),
            ("a:y", "first"),
            ("extra:z", "second"),
        ];
        assert_eq!(texts.len(), expected.len());
        for ((id, text), (wanted_id, wanted_text)) in texts.iter().zip(expected) {
            assert_eq!((id.as_str(), text.as_str()), (wanted_id, wanted_text));
        }
    }

    #[test]
    fn stacks_list_every_copy_bottom_up_and_filters_clear_what_is_below() {
        let scratch = Scratch::new("stacks");
        scratch.pack("low");
        scratch.pack("mid");
        scratch.write(
            "high/pack.mcmeta",
            r#"{"pack": {"description": "x", "min_format": 121, "max_format": 121},
                "filter": {"block": [{"namespace": "a", "path": "gone"}]}}"#,
        );
        for pack in ["low", "mid", "high"] {
            scratch.write(&format!("{pack}/data/a/tags/function/t.json"), "{}");
        }
        scratch.write("low/data/a/tags/function/gone.json", "{}");
        scratch.write("high/data/a/tags/function/gone.json", "{}");
        let stacks =
            manager(&scratch, &["low", "mid", "high"]).list_stacks("tags/function", ".json");
        let packs: Vec<Vec<&str>> = stacks
            .iter()
            .map(|stack| {
                stack
                    .iter()
                    .map(|resource| resource.pack.as_str())
                    .collect()
            })
            .collect();
        assert_eq!(
            packs,
            [vec!["file/high"], vec!["file/low", "file/mid", "file/high"]]
        );
    }
}
