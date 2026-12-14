//! 在选中的包里按 `data/<命名空间>/<目录>/…` 查资源（官方
//! `MultiPackResourceManager` + `FallbackResourceManager` + `PathPackResources` +
//! `OverlayedPackResources`）。
//!
//! Resource lookup under `data/<namespace>/<directory>/…` across the selected packs
//! (official `MultiPackResourceManager`, `FallbackResourceManager`, `PathPackResources`
//! and `OverlayedPackResources`).

use std::{collections::BTreeMap, io, sync::Arc};

use crate::{
    archive::{Archive, safe_path},
    directory::Directory,
    ident,
    meta::Filter,
    repository::{Pack, PackFiles, PackSource, Sources},
};

/// 按命名空间和路径排列的内置文件，键形如 `minecraft/recipe/stick.json`。
/// Built-in files keyed by namespace and path, such as `minecraft/recipe/stick.json`.
pub type BuiltinFiles = &'static [(&'static str, &'static str)];

#[derive(Debug, Clone)]
enum Content {
    Directory(Arc<Directory>, String),
    Archive(Arc<Archive>, String),
    BuiltIn(&'static [u8]),
}

/// 生效的某个文件和提供它的包。
/// A resource and the selected pack that supplies it.
#[derive(Debug, Clone)]
pub struct Resource {
    /// 资源的命名空间。
    /// The resource namespace.
    pub namespace: String,
    /// 命名空间内的文件路径，含目录和扩展名。
    /// The file path within the namespace, including directory and extension.
    pub path: String,
    /// 提供这份文件的选中包 ID。
    /// The selected pack id supplying this file.
    pub pack: String,
    content: Content,
}

impl Resource {
    /// 官方 `FileToIdConverter.fileToId`。
    /// The key returned by `FileToIdConverter.fileToId`.
    pub fn id(&self, directory: &str, extension: &str) -> String {
        let inner = &self.path[directory.len() + 1..self.path.len() - extension.len()];
        format!("{}:{inner}", self.namespace)
    }

    /// 读取胜出的文件，读取错误指明包和条目。
    /// Read the winning file, identifying its pack and entry on error.
    pub fn read(&self) -> io::Result<Vec<u8>> {
        let (name, result) = match &self.content {
            Content::Directory(dir, name) => (name, dir.read(name)),
            Content::Archive(zip, name) => (name, zip.read(name)),
            Content::BuiltIn(data) => return Ok(data.to_vec()),
        };
        result.map_err(|error| {
            io::Error::new(error.kind(), format!("{}!/{name}: {error}", self.pack))
        })
    }

    /// 此文件是否来自核心包。
    /// Whether the core pack provided this file.
    pub fn is_builtin(&self) -> bool {
        matches!(self.content, Content::BuiltIn(_))
    }
}

#[derive(Debug, Clone)]
struct Opened {
    id: String,
    filter: Option<Filter>,
    builtin: Option<BuiltinFiles>,
    files: BTreeMap<String, Content>,
}

/// 官方 `MultiPackResourceManager`。所有权只覆盖这一次加载。
/// The resource stack for a single load.
#[derive(Debug, Clone, Default)]
pub struct ResourceManager {
    packs: Vec<Opened>,
    builtin: BuiltinFiles,
}

impl ResourceManager {
    /// 按从低到高的选中顺序打开同一次发现中的资源。
    /// Open resources from the same discovery in increasing selection priority.
    pub fn new<'a>(
        packs: impl IntoIterator<Item = &'a Pack>,
        sources: &Sources,
        builtin: BuiltinFiles,
    ) -> io::Result<Self> {
        let mut opened = Vec::new();
        for pack in packs {
            let layer = Opened::new(pack, sources, builtin)
                .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", pack.id)))?;
            opened.push(layer);
        }
        Ok(Self {
            packs: opened,
            builtin,
        })
    }

    /// 同一批已打开的包换一份内置底层，用来查另一类核心资源。
    /// The same opened packs over another set of built-in files, for a different class of core resources.
    pub fn with_builtin(&self, builtin: BuiltinFiles) -> Self {
        let mut packs = self.packs.clone();
        for pack in &mut packs {
            if pack.builtin.is_some() {
                pack.builtin = Some(builtin);
            }
        }
        Self { packs, builtin }
    }

    /// 选中的包会不会影响这些目录下的文件：任何一个过滤器，或者包里有这些目录的文件。
    /// 没有时这些目录的生效内容就是内置底层，调用方不必再逐个目录列文件。
    ///
    /// Whether the selected packs can affect files under these directories: any filter, or a pack file
    /// in one of them. Otherwise the effective content is the built-in layer and callers need not list
    /// each directory.
    pub fn touches(&self, directories: &[&str], extension: &str) -> bool {
        if !self.packs.iter().any(|pack| pack.builtin.is_some()) {
            return true;
        }
        self.packs.iter().any(|pack| {
            pack.filter.is_some()
                || pack.files.keys().any(|key| {
                    key.split_once('/').is_some_and(|(_, path)| {
                        path.ends_with(extension)
                            && directories.iter().any(|directory| {
                                path.strip_prefix(directory)
                                    .is_some_and(|rest| rest.starts_with('/'))
                            })
                    })
                })
        })
    }

    /// 最底层的内置资源会不会被已选包的过滤器屏蔽。
    /// Whether a selected pack hides a resource in the built-in bottom layer.
    pub fn hides_builtin(&self, namespace: &str, path: &str) -> bool {
        self.packs
            .iter()
            .filter_map(|pack| pack.filter.as_ref())
            .any(|filter| filter.namespace_filtered(namespace) && filter.path_filtered(path))
    }

    /// 过滤器屏蔽这份文件的包里优先级最高的那个。
    /// The highest-priority selected pack whose filter hides this file.
    pub fn hidden_by(&self, namespace: &str, path: &str) -> Option<&str> {
        self.packs
            .iter()
            .rev()
            .find(|pack| {
                pack.filter.as_ref().is_some_and(|filter| {
                    filter.namespace_filtered(namespace) && filter.path_filtered(path)
                })
            })
            .map(|pack| pack.id.as_str())
    }

    /// 生效的文件是否仍是核心包原表。标签需要每一层都相同。
    /// Whether the effective files still match the core layer, including every layer for tags.
    pub fn unchanged(&self, directory: &str, extension: &str, stacked: bool) -> bool {
        if self.packs.len() == 1 && self.packs[0].builtin.is_some() {
            return true;
        }
        let prefix = format!("{directory}/");
        let matches = |key: &str| {
            key.split_once('/')
                .is_some_and(|(_, path)| path.starts_with(&prefix) && path.ends_with(extension))
        };
        let expected = self.builtin.iter().filter(|(key, _)| matches(key)).count();
        let stacks = self.list_stacks(directory, extension);
        stacks.len() == expected
            && stacks.iter().all(|stack| {
                (!stacked || stack.len() == 1) && stack.last().is_some_and(Resource::is_builtin)
            })
    }

    /// 每个名字取最上面的文件。
    /// List the highest-priority file for each key.
    pub fn list(&self, directory: &str, extension: &str) -> Vec<Resource> {
        self.list_stacks(directory, extension)
            .into_iter()
            .filter_map(|mut stack| stack.pop())
            .collect()
    }

    /// 文件按路径、命名空间排序，同名的从低到高。
    /// List by path then namespace, with each stack in increasing priority.
    pub fn list_stacks(&self, directory: &str, extension: &str) -> Vec<Vec<Resource>> {
        let prefix = format!("{directory}/");
        let mut stacks: BTreeMap<(String, String), Vec<Resource>> = BTreeMap::new();
        for pack in &self.packs {
            if let Some(filter) = &pack.filter {
                stacks.retain(|(path, ns), _| {
                    !filter.namespace_filtered(ns) || !filter.path_filtered(path)
                });
            }
            let mut push = |key: &str, content: &Content| {
                let Some((ns, path)) = key.split_once('/') else {
                    return;
                };
                if path.starts_with(&prefix) && path.ends_with(extension) {
                    stacks
                        .entry((path.to_owned(), ns.to_owned()))
                        .or_default()
                        .push(Resource {
                            namespace: ns.to_owned(),
                            path: path.to_owned(),
                            pack: pack.id.clone(),
                            content: content.clone(),
                        });
                }
            };
            for &(key, data) in pack.builtin.unwrap_or_default() {
                push(key, &Content::BuiltIn(data.as_bytes()));
            }
            for (key, content) in &pack.files {
                push(key, content);
            }
        }
        stacks.into_values().collect()
    }
}

impl Opened {
    fn new(pack: &Pack, sources: &Sources, builtin: BuiltinFiles) -> io::Result<Self> {
        if let Some(error) = &pack.meta.filter_error {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("pack.mcmeta filter: {error}"),
            ));
        }
        let mut layer = Self {
            id: pack.id.clone(),
            filter: pack.meta.filter.clone(),
            builtin: (pack.source == PackSource::BuiltIn).then_some(builtin),
            files: BTreeMap::new(),
        };
        if pack.source == PackSource::BuiltIn {
            return Ok(layer);
        }
        let files = sources
            .files
            .get(&pack.id)
            .ok_or_else(|| io::Error::other("pack was not discovered"))?;
        let directory_entries;
        let entries = match files {
            PackFiles::Directory(dir) => {
                directory_entries = dir.entries(&pack.meta.overlays)?;
                &directory_entries[..]
            }
            PackFiles::Archive(zip) => zip.entries(),
        };
        for prefix in std::iter::once("data/".to_owned())
            .chain(pack.meta.overlays.iter().map(|dir| format!("{dir}/data/")))
        {
            for entry in entries {
                let Some(key) = entry.strip_prefix(&prefix) else {
                    continue;
                };
                let Some((ns, path)) = key.split_once('/') else {
                    continue;
                };
                if !safe_path(key) || !ident::valid_namespace(ns) || !ident::valid_path(path) {
                    continue;
                }
                let content = match files {
                    PackFiles::Directory(dir) => Content::Directory(Arc::clone(dir), entry.clone()),
                    PackFiles::Archive(zip) => Content::Archive(Arc::clone(zip), entry.clone()),
                };
                layer.files.insert(key.to_owned(), content);
            }
        }
        Ok(layer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::{PackConfig, Repository, tests::Scratch};

    fn manager(scratch: &Scratch, order: &[&str]) -> ResourceManager {
        let mut repository = Repository::new(Some(scratch.0.clone()));
        let (_, sources) = repository.configure(&PackConfig::default());
        let ids: Vec<String> = order.iter().map(|name| format!("file/{name}")).collect();
        repository.set_selected(&ids);
        ResourceManager::new(repository.selected_packs(), &sources, &[]).unwrap()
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
                "b:hide_me@file/low",
                "c:hide_own@file/high",
                "a:keep@file/low"
            ]
        );
        // 过滤器在下面时什么都挡不住。
        // A filter below hides nothing.
        let swapped = manager(&scratch, &["high", "low"]).list("function", ".mcfunction");
        assert_eq!(swapped.len(), 4);
    }

    #[test]
    fn filters_apply_lookaround_and_backreferences_to_pack_files() {
        let scratch = Scratch::new("extended-filter");
        scratch.pack("low");
        scratch.write("high/pack.mcmeta", r#"{"pack":{"description":"filter","min_format":121,"max_format":121},
            "filter":{"block":[{"namespace":"^(?!keep)","path":"(?<=function/)([a-z]+)/\\1(?=\\.mcfunction$)"}]}}"#);
        scratch.write("low/data/test/function/same/same.mcfunction", "");
        scratch.write("low/data/test/function/same/other.mcfunction", "");
        scratch.write("low/data/keep/function/same/same.mcfunction", "");
        let found = manager(&scratch, &["low", "high"]).list("function", ".mcfunction");
        assert_eq!(
            summary(&found),
            ["test:same/other@file/low", "keep:same/same@file/low"]
        );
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

#[cfg(test)]
mod pack_tests {
    use super::*;
    use crate::repository::{PackConfig, Repository, tests::Scratch};
    use std::{fs::File, io::Write};
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    const META: &str = r#"{"pack":{"description":"test","min_format":121,"max_format":121},"overlays":{"entries":[{"directory":"current","min_format":121,"max_format":121}]}}"#;
    const BASE: BuiltinFiles = &[
        ("a/recipe/stick.json", "core stick"),
        ("a/tags/item/wood.json", "core wood"),
    ];

    fn write_archive(
        scratch: &Scratch,
        name: &str,
        files: &[(&str, &str)],
        method: CompressionMethod,
    ) {
        let mut writer = ZipWriter::new(File::create(scratch.0.join(name)).unwrap());
        for &(name, data) in files {
            writer
                .start_file(
                    name,
                    SimpleFileOptions::default().compression_method(method),
                )
                .unwrap();
            writer.write_all(data.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }

    fn opened(scratch: &Scratch, order: &[&str]) -> io::Result<ResourceManager> {
        let mut repo = Repository::new(Some(scratch.0.clone()));
        let sources = repo.reload();
        sources.validate(|id| order.contains(&id))?;
        repo.set_selected(&order.iter().map(|&id| id.to_owned()).collect::<Vec<_>>());
        ResourceManager::new(repo.selected_packs(), &sources, BASE)
    }

    #[test]
    fn archives_and_directories_have_the_same_winners_and_tag_stacks() {
        let scratch = Scratch::new("archive-overlays");
        let files = [
            ("pack.mcmeta", META),
            ("data/a/recipe/stick.json", "pack base"),
            ("current/data/a/recipe/stick.json", "overlay"),
            ("data/a/tags/item/wood.json", "base tag"),
            ("current/data/a/tags/item/wood.json", "overlay tag"),
            ("data/other/recipe/stick.json", "other"),
        ];
        for &(path, data) in &files {
            scratch.write(&format!("folder/{path}"), data);
        }
        write_archive(&scratch, "packed.zip", &files, CompressionMethod::Deflated);
        for pack in ["file/folder", "file/packed.zip"] {
            let manager = opened(&scratch, &["vanilla", pack]).unwrap();
            let recipes = manager.list("recipe", ".json");
            assert_eq!(recipes.len(), 2);
            assert_eq!(recipes[0].namespace, "a");
            assert_eq!(recipes[0].pack, pack);
            assert_eq!(recipes[0].read().unwrap(), b"overlay");
            assert_eq!(recipes[1].read().unwrap(), b"other");
            let tags = manager.list_stacks("tags/item", ".json");
            assert_eq!(tags.len(), 1);
            assert_eq!(tags[0].len(), 2);
            assert!(tags[0][0].is_builtin());
            assert_eq!(tags[0][0].read().unwrap(), b"core wood");
            assert_eq!(tags[0][1].read().unwrap(), b"overlay tag");
        }
    }

    #[test]
    fn metadata_alone_can_delete_core_files_and_reversing_the_order_restores_them() {
        let scratch = Scratch::new("filter-core");
        let meta = r#"{"pack":{"description":"filter","min_format":121,"max_format":121},"filter":{"block":[{"namespace":"^a$","path":"^recipe/"}]}}"#;
        write_archive(
            &scratch,
            "filter.zip",
            &[("pack.mcmeta", meta)],
            CompressionMethod::Stored,
        );
        let filtered = opened(&scratch, &["vanilla", "file/filter.zip"]).unwrap();
        assert!(filtered.list("recipe", ".json").is_empty());
        assert!(!filtered.unchanged("recipe", ".json", false));
        assert!(filtered.unchanged("tags/item", ".json", true));
        let restored = opened(&scratch, &["file/filter.zip", "vanilla"]).unwrap();
        assert!(restored.unchanged("recipe", ".json", false));
        assert_eq!(
            restored.list("recipe", ".json")[0].read().unwrap(),
            b"core stick"
        );
        assert!(
            opened(&scratch, &["file/filter.zip"])
                .unwrap()
                .list("tags/item", ".json")
                .is_empty()
        );
    }

    #[test]
    fn a_damaged_winning_entry_reports_the_pack_and_member() {
        let scratch = Scratch::new("crc");
        let name = "data/a/recipe/x.json";
        write_archive(
            &scratch,
            "damaged.zip",
            &[("pack.mcmeta", META), (name, "unique payload")],
            CompressionMethod::Stored,
        );
        let path = scratch.0.join("damaged.zip");
        let mut bytes = std::fs::read(&path).unwrap();
        let offset = bytes
            .windows(14)
            .position(|s| s == b"unique payload")
            .unwrap();
        bytes[offset] ^= 1;
        std::fs::write(path, bytes).unwrap();
        let manager = opened(&scratch, &["file/damaged.zip"]).unwrap();
        let err = manager.list("recipe", ".json")[0]
            .read()
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("file/damaged.zip!/data/a/recipe/x.json"),
            "{err}"
        );
    }

    #[test]
    fn zip_requires_root_metadata_and_only_a_selected_unsupported_filter_fails() {
        let scratch = Scratch::new("zip-discovery");
        write_archive(
            &scratch,
            "nested.zip",
            &[("outer/pack.mcmeta", META)],
            CompressionMethod::Stored,
        );
        scratch.write("broken.zip", "bad archive");
        let meta = r#"{"pack":{"description":"filter"},"filter":{"block":[{"path":"(?=recipe"}]}}"#;
        scratch.write("unsupported/pack.mcmeta", meta);
        let mut repo = Repository::new(Some(scratch.0.clone()));
        let (config, sources) = repo.configure(&PackConfig::default());
        assert_eq!(config.enabled, ["vanilla", "file/unsupported"]);
        assert!(
            sources
                .validate(|id| id == "file/broken.zip")
                .unwrap_err()
                .to_string()
                .contains("broken.zip")
        );
        assert!(
            opened(&scratch, &["file/unsupported"])
                .unwrap_err()
                .to_string()
                .contains("file/unsupported: pack.mcmeta filter")
        );
        scratch.write(
            "unsupported/pack.mcmeta",
            r#"{"pack":{"description":"filter"},"filter":{"block":[{"path":"(?=recipe)"}]}}"#,
        );
        assert!(opened(&scratch, &["file/unsupported"]).is_ok());
        assert!(opened(&scratch, &["vanilla"]).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn links_are_never_opened_as_metadata_overlays_or_data() {
        use std::os::unix::fs::symlink;
        let scratch = Scratch::new("ignore-links");
        scratch.write("real/pack.mcmeta", META);
        scratch.write("real/data/a/recipe/x.json", "inside");
        scratch.pack("linked");
        symlink("../real/data", scratch.0.join("linked/data")).unwrap();
        symlink("../real", scratch.0.join("real/current")).unwrap();
        std::fs::create_dir(scratch.0.join("metadata")).unwrap();
        symlink(
            "../real/pack.mcmeta",
            scratch.0.join("metadata/pack.mcmeta"),
        )
        .unwrap();
        assert!(
            opened(&scratch, &["file/linked"])
                .unwrap()
                .list("recipe", ".json")
                .is_empty()
        );
        let mut repo = Repository::new(Some(scratch.0.clone()));
        let (config, _) = repo.configure(&PackConfig::default());
        assert_eq!(config.enabled, ["vanilla", "file/linked", "file/real"]);
        assert_eq!(
            opened(&scratch, &["file/real"])
                .unwrap()
                .list("recipe", ".json")
                .len(),
            1
        );
    }
}
