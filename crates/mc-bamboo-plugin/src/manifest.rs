use crate::{
    facts::PluginFacts,
    report::{PluginInfo, PluginSource, PluginState, SkipReason},
    shelf::Mark,
};
use mc_bamboo_plugin_abi::ABI_MAJOR;
use semver::{Version, VersionReq};
use serde::Deserialize;
pub(crate) mod package;
pub(crate) use package::CACHE_DIR;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};
use tracing::{error, warn};

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) struct Manifest {
    pub id: String,
    pub name: String,
    pub version: Version,
    pub abi: u16,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub dependencies: BTreeMap<String, VersionReq>,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, VersionReq>,
}

/// 清单里认得的键。 / The keys a manifest may have.
const KEYS: [&str; 8] = [
    "id",
    "name",
    "version",
    "abi",
    "authors",
    "description",
    "dependencies",
    "optional-dependencies",
];

/// 把 `a` 改成 `b` 要动几个字。 / Single-character edits that turn `a` into `b`.
fn distance(a: &str, b: &str) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, a) in a.bytes().enumerate() {
        let mut corner = std::mem::replace(&mut row[0], i + 1);
        for (j, b) in b.bytes().enumerate() {
            let replace = corner + usize::from(a != b);
            corner = row[j + 1];
            row[j + 1] = replace.min(corner + 1).min(row[j] + 1);
        }
    }
    row[b.len()]
}

/// 写错的键多半是想写哪一个；差得太远就不猜。
/// The key a misspelt one was most likely meant to be, or none when nothing is close.
fn meant(key: &str) -> Option<&'static str> {
    let key = key.to_lowercase().replace(['_', ' '], "-");
    KEYS.into_iter()
        .map(|known| (distance(&key, known), known))
        .min()
        .filter(|(edits, known)| *edits <= known.len() / 4 + 1)
        .map(|(_, known)| known)
}

impl Manifest {
    /// 读清单。不认识的键照旧不影响装载，只提醒一行：写错的 `[dependencies]` 会让插件在依赖
    /// 没装时也装上去。
    ///
    /// Reads a manifest. Unknown keys still do not stop the plugin but are reported once each:
    /// a misspelt `[dependencies]` lets the plugin load without what it needs.
    fn parse(text: &str, path: &Path) -> io::Result<Self> {
        let table: toml::Table = text.parse().map_err(io::Error::other)?;
        for key in table.keys().filter(|key| !KEYS.contains(&key.as_str())) {
            let hint =
                meant(key).map_or_else(String::new, |known| format!(", did you mean \"{known}\""));
            warn!(
                path = %path.display(),
                "plugin.toml has an unknown key \"{key}\"{hint}; the known keys are {}",
                KEYS.join(", ")
            );
        }
        // 从原文再读一遍，出错时带行号。 / Read from the text again so errors carry a line number.
        toml::from_str(text).map_err(io::Error::other)
    }

    pub(crate) fn declared_dependencies(&self) -> Vec<crate::PluginDependency> {
        let mut entries =
            Vec::with_capacity(self.dependencies.len() + self.optional_dependencies.len());
        for (optional, group) in [
            (false, &self.dependencies),
            (true, &self.optional_dependencies),
        ] {
            entries.extend(
                group
                    .iter()
                    .map(|(id, requirement)| crate::PluginDependency {
                        id: id.clone(),
                        requirement: requirement.to_string(),
                        optional,
                    }),
            );
        }
        entries
    }
}

pub(crate) struct Candidate {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub library: PathBuf,
    pub source: PluginSource,
    pub extracted_pack: Option<std::sync::Arc<package::Pack>>,
    /// 包里带 `datapack/`。 / The package bundles a `datapack/`.
    pub has_pack: bool,
    /// 见 [`PluginInfo::digest`]。 / See [`PluginInfo::digest`].
    pub digest: String,
}

/// 发现阶段跳过的包。 / A package skipped during discovery.
pub(crate) struct Skipped {
    pub key: String,
    pub source: PluginSource,
    pub manifest: Option<Manifest>,
    pub reason: SkipReason,
    pub detail: String,
    pub facts: Option<PluginFacts>,
}

impl Skipped {
    pub fn info(&self) -> PluginInfo {
        let mut info = PluginInfo::from_manifest(
            self.manifest.as_ref(),
            &self.key,
            self.source.clone(),
            PluginState::Skipped {
                reason: self.reason,
                detail: self.detail.clone(),
            },
        );
        info.digest = package::digest(&self.source);
        info.facts.clone_from(&self.facts);
        info
    }
}

impl Candidate {
    fn skip(self, reason: SkipReason, detail: String) -> Skipped {
        Skipped {
            key: self.manifest.id.clone(),
            source: self.source,
            manifest: Some(self.manifest),
            reason,
            detail,
            // 前置和成环的情况最后一起补，见 `facts::explain`。 / Filled in by `facts::explain`.
            facts: None,
        }
    }
}

/// 发现的结果：装载序的候选和跳过的包。 / Ordered candidates and skipped packages.
#[derive(Default)]
pub(crate) struct Found {
    pub candidates: Vec<Candidate>,
    pub skipped: Vec<Skipped>,
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn read(dir: &Path) -> io::Result<Option<Manifest>> {
    match fs::read_to_string(dir.join("plugin.toml")) {
        Ok(text) => Manifest::parse(&text, dir).map(Some),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

enum Source {
    Directory(PathBuf),
    Archive(PathBuf, Box<package::Archive>),
}

impl Source {
    fn name(&self) -> Option<&str> {
        match self {
            Self::Directory(dir) => dir.file_name()?.to_str(),
            Self::Archive(path, _) => path.file_stem()?.to_str(),
        }
    }

    /// 这就是插件的散装目录，也是它放数据的地方。 / The plugin's own loose directory.
    fn is_home_of(&self, id: &str) -> bool {
        matches!(self, Self::Directory(_)) && self.name() == Some(id)
    }

    fn path(&self) -> &Path {
        match self {
            Self::Directory(path) | Self::Archive(path, _) => path,
        }
    }

    fn report(&self) -> PluginSource {
        let path = std::path::absolute(self.path()).unwrap_or_else(|_| self.path().to_owned());
        match self {
            Self::Directory(_) => PluginSource::Directory { path },
            Self::Archive(..) => PluginSource::Archive {
                path,
                target: crate::TARGET,
            },
        }
    }
}

#[cfg(all(test, unix))]
fn candidate(source: Source, manifest: Manifest) -> Result<Candidate, String> {
    candidate_in(source, manifest, false).map_err(|refused| refused.1)
}

type Refused = Box<(SkipReason, String, Manifest)>;

// 只读扫描不解压、不建目录，只看包里有没有当前平台的库。
// A read-only scan neither extracts nor creates directories.
fn candidate_in(source: Source, manifest: Manifest, scan: bool) -> Result<Candidate, Refused> {
    let refuse = |reason, detail: String, manifest| Box::new((reason, detail, manifest));
    // zip 的文件名随便；散装目录同时是数据目录，要和 id 一样。
    // A zip may have any name. A loose directory also holds the data, so its name is the id.
    let named = matches!(source, Source::Archive(..)) || source.name() == Some(&manifest.id);
    if !valid_id(&manifest.id) || !named {
        let detail = format!(
            "the id must be a valid plugin id and match the directory name: {}",
            manifest.id
        );
        return Err(refuse(SkipReason::Manifest, detail, manifest));
    }
    if manifest.abi != ABI_MAJOR {
        let detail = format!(
            "requires ABI major {}, host provides {ABI_MAJOR}",
            manifest.abi
        );
        return Err(refuse(SkipReason::Abi, detail, manifest));
    }
    let report = source.report();
    let is_archive = matches!(source, Source::Archive(..));
    let path = match std::path::absolute(source.path()) {
        Ok(path) => path,
        Err(e) => return Err(refuse(SkipReason::Manifest, e.to_string(), manifest)),
    };
    let dir = if is_archive {
        path.with_file_name(&manifest.id)
    } else {
        path.clone()
    };
    if dir.to_str().is_none() {
        let detail = "plugin directory is not valid UTF-8".to_owned();
        return Err(refuse(SkipReason::Manifest, detail, manifest));
    }
    let name = libloading::library_filename(&manifest.id);
    let (library, extracted_pack, has_pack, digest) = match source {
        Source::Directory(_) => {
            let library = dir.join("lib").join(crate::TARGET).join(name);
            (library, None, dir.join("datapack").is_dir(), String::new())
        }
        Source::Archive(_, mut archive) if scan => {
            if !archive.has_library(&name) {
                let detail = format!("missing library for {}", crate::TARGET);
                return Err(refuse(SkipReason::MissingLibrary, detail, manifest));
            }
            return Ok(Candidate {
                manifest,
                dir,
                library: path,
                digest: package::digest(&report),
                source: report,
                extracted_pack: None,
                has_pack: archive.has_datapack(),
            });
        }
        Source::Archive(_, archive) => {
            let (library, pack, digest) = match archive.install(&path, &name) {
                Ok(installed) => installed,
                Err(e) => return Err(refuse(archive_reason(&e), e, manifest)),
            };
            if let Err(e) = fs::create_dir_all(&dir) {
                return Err(refuse(SkipReason::LoadFailed, e.to_string(), manifest));
            }
            let has_pack = pack.is_some();
            (library, pack.map(std::sync::Arc::new), has_pack, digest)
        }
    };
    if !library.is_file() {
        let detail = format!(
            "missing library for {}: {}",
            crate::TARGET,
            library.display()
        );
        return Err(refuse(SkipReason::MissingLibrary, detail, manifest));
    }
    // 散装的库也从缓存里打开：库装进来就不卸载，同一个路径再打开还是内存里那份旧的；Windows 上
    // 还会占着文件，删不掉换不了。
    // Loose libraries open from the cache as well. A library is never unloaded, so opening its path
    // again yields the old one in memory, and on Windows the file could not be replaced or deleted.
    let (library, digest) = if is_archive {
        (library, digest)
    } else {
        let digest = package::digest(&report);
        let cached = if scan {
            None
        } else {
            package::cache_loose(&dir, &library)
                .inspect_err(|e| warn!(plugin = %manifest.id, %e, "cannot open the library from the cache; opening it in place, so a new version of it needs the whole program restarted"))
                .ok()
        };
        (cached.unwrap_or(library), digest)
    };
    Ok(Candidate {
        digest,
        manifest,
        dir,
        library,
        source: report,
        extracted_pack,
        has_pack,
    })
}

fn archive_reason(error: &str) -> SkipReason {
    if error.starts_with("missing library for ") {
        SkipReason::MissingLibrary
    } else {
        SkipReason::LoadFailed
    }
}

#[cfg(test)]
pub(crate) fn discover(plugins: &Path) -> Vec<Candidate> {
    find(plugins, false).candidates
}

/// 扫描 `plugins/` 并排序；`scan` 为真时只读，不解压 zip。
/// Scan `plugins/` and order the result; with `scan` nothing is extracted.
pub(crate) fn find(plugins: &Path, scan: bool) -> Found {
    try_find(plugins, scan).unwrap_or_else(|e| {
        error!(path = %plugins.display(), %e, "cannot discover plugins");
        Found::default()
    })
}

/// Explicit preflight must distinguish an empty folder from a failed read.
pub(crate) fn try_find(plugins: &Path, scan: bool) -> io::Result<Found> {
    let entries = match fs::read_dir(plugins) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound && plugins.symlink_metadata().is_err() => {
            return Ok(Found::default());
        }
        Err(e) => return Err(e),
    };
    let mut found = BTreeMap::<String, Vec<_>>::new();
    let mut skipped = Vec::new();
    for entry in entries {
        let mut seen = None;
        let parsed = entry.and_then(|e| {
            let path = e.path();
            let meta = fs::metadata(&path)?;
            if meta.is_dir() {
                seen = Some((Source::Directory(path.clone()).report(), path.clone()));
                return read(&path)
                    .map(|manifest| manifest.map(|m| (Source::Directory(path.clone()), m)))
                    .map_err(|e| io::Error::other(format!("{}: {e}", path.display())));
            }
            if path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                && meta.is_file()
            {
                seen = Some((
                    PluginSource::Archive {
                        path: std::path::absolute(&path).unwrap_or_else(|_| path.clone()),
                        target: crate::TARGET,
                    },
                    path.clone(),
                ));
                return package::Archive::open(&path)
                    .map(|(archive, manifest)| {
                        Some((Source::Archive(path.clone(), Box::new(archive)), manifest))
                    })
                    .map_err(|e| io::Error::other(format!("{}: {e}", path.display())));
            }
            Ok(None)
        });
        match parsed {
            Ok(Some((source, manifest))) => found
                .entry(manifest.id.clone())
                .or_default()
                .push((source, manifest)),
            Ok(None) => {}
            Err(e) => {
                error!(%e, "cannot read plugin manifest");
                if let Some((source, path)) = seen {
                    let facts = package::unreadable(&source, &e.to_string());
                    let key = match &source {
                        PluginSource::Directory { .. } => path.file_name(),
                        PluginSource::Archive { .. } => path.file_stem(),
                    };
                    skipped.push(Skipped {
                        key: key.map_or_else(String::new, |k| k.to_string_lossy().into_owned()),
                        source,
                        manifest: None,
                        reason: SkipReason::Manifest,
                        detail: e.to_string(),
                        facts: Some(facts),
                    });
                } else if scan {
                    return Err(e);
                }
            }
        }
    }
    let mut candidates = BTreeMap::new();
    for (id, mut entries) in found {
        let mark = Mark::read(plugins, &id);
        if mark.code && scan {
            // 下次开服就删掉，当作已经没有了。散装的和 zip 都有时先删散装的，和真的删时一样。
            // Gone at the next start, so it no longer shows. With both kinds present the loose one
            // goes first, as when it is really removed.
            let loose = entries.iter().any(|(source, _)| source.is_home_of(&id));
            entries.retain(|(source, _)| (loose || mark.folder) && !source.is_home_of(&id));
        }
        let Some((source, manifest)) = choose(&id, entries, &mut skipped) else {
            continue;
        };
        let report = source.report();
        // 真要装的时候标记还在，就是没删成。数据没清掉也不装，不然它写了新的，下次开服又被清掉。
        // A mark that is still there when loading could not be carried out. That goes for data as
        // well, or the plugin would write new data only to lose it at the next start.
        if mark.off || mark.code || (mark.data && !scan) {
            let detail = if mark.off {
                format!("turned off by {id}.off")
            } else {
                format!("{id}.remove could not be carried out")
            };
            skipped.push(Skipped {
                key: id,
                source: report,
                manifest: Some(manifest),
                reason: SkipReason::TurnedOff,
                detail,
                facts: None,
            });
            continue;
        }
        match candidate_in(source, manifest, scan) {
            Ok(c) => {
                candidates.insert(id, c);
            }
            Err(refused) => {
                let (reason, detail, manifest) = *refused;
                error!(plugin = %id, reason = %detail, "skipping plugin");
                skipped.push(Skipped {
                    key: id,
                    facts: facts_of(reason, &manifest, &report),
                    source: report,
                    manifest: Some(manifest),
                    reason,
                    detail,
                });
            }
        }
    }
    let candidates = order(candidates, &mut skipped);
    Ok(Found {
        candidates,
        skipped,
    })
}

/// 同一个 id 的几份里用哪一份：版本最高的。升级时忘了删旧包很常见，不该连新的也不装。版本一样
/// 就分不出来，都不装。散装目录名字不对的本来就用不了，不参加。
///
/// Which of several packages with one id is used: the highest version, since a forgotten old
/// package is common and must not take the new one down with it. Equal versions leave no choice and
/// none is used. A misnamed directory never loads and does not take part.
fn choose(
    id: &str,
    mut entries: Vec<(Source, Manifest)>,
    skipped: &mut Vec<Skipped>,
) -> Option<(Source, Manifest)> {
    let rank = |(source, manifest): &(Source, Manifest)| {
        let fits = matches!(source, Source::Archive(..)) || source.is_home_of(id);
        (fits, manifest.version.clone())
    };
    entries.sort_by_cached_key(|entry| (rank(entry), entry.0.path().to_owned()));
    let best = rank(entries.last()?);
    let tie = entries.iter().filter(|entry| rank(entry) == best).count() > 1;
    let chosen = if tie { None } else { entries.pop() };
    let name = |source: &Source| crate::report::file_name(source.path());
    let top: Vec<_> = match &chosen {
        Some((source, _)) => vec![name(source)],
        None => entries
            .iter()
            .filter(|entry| rank(entry) == best)
            .map(|(source, _)| name(source))
            .collect(),
    };
    for (source, manifest) in entries {
        error!(plugin = %id, path = %source.path().display(), "duplicate plugin id");
        let own = name(&source);
        let other = top.iter().find(|name| **name != own).cloned();
        skipped.push(Skipped {
            key: id.to_owned(),
            source: source.report(),
            manifest: Some(manifest),
            reason: SkipReason::DuplicateId,
            detail: format!("another package also declares the id {id}"),
            facts: Some(PluginFacts::DuplicateId {
                other: other.unwrap_or_default(),
                other_version: best.1.to_string(),
            }),
        });
    }
    chosen
}

fn facts_of(reason: SkipReason, manifest: &Manifest, source: &PluginSource) -> Option<PluginFacts> {
    match reason {
        SkipReason::Manifest => Some(PluginFacts::Manifest {
            line: None,
            key: Some("id".to_owned()),
        }),
        SkipReason::Abi => Some(PluginFacts::abi(manifest.abi)),
        SkipReason::MissingLibrary => Some(PluginFacts::MissingLibrary {
            wanted: crate::TARGET.to_owned(),
            has: package::targets(source),
        }),
        _ => None,
    }
}

type Candidates = BTreeMap<String, Candidate>;

fn remove_missing(all: &mut Candidates, skipped: &mut Vec<Skipped>) {
    loop {
        let mut skip = Vec::new();
        for (id, plugin) in all.iter() {
            for (required, version) in &plugin.manifest.dependencies {
                if !all
                    .get(required)
                    .is_some_and(|c| version.matches(&c.manifest.version))
                {
                    error!(plugin = %id, dependency = %required, %version, "missing or incompatible required plugin");
                    skip.push((id.clone(), format!("requires {required} {version}")));
                    break;
                }
            }
        }
        if skip.is_empty() {
            return;
        }
        for (id, detail) in skip {
            if let Some(c) = all.remove(&id) {
                skipped.push(c.skip(SkipReason::Dependency, detail));
            }
        }
    }
}

fn edges<'a>(manifest: &'a Manifest, all: &'a Candidates) -> impl Iterator<Item = &'a String> {
    manifest
        .dependencies
        .keys()
        .chain(
            manifest
                .optional_dependencies
                .iter()
                .filter_map(|(id, req)| {
                    all.get(id)
                        .filter(|c| req.matches(&c.manifest.version))
                        .map(|_| id)
                }),
        )
}

// 只有队列无法前进时找环。环外节点仍可能在可选依赖被剔除后装载。
// Find cycles only when blocked: optional dependants outside a cycle can still load.
fn in_cycle(id: &String, all: &Candidates) -> bool {
    let mut seen = BTreeSet::new();
    let mut todo: Vec<_> = edges(&all[id].manifest, all).collect();
    while let Some(dep) = todo.pop() {
        if dep == id {
            return true;
        }
        if seen.insert(dep)
            && let Some(candidate) = all.get(dep)
        {
            todo.extend(edges(&candidate.manifest, all));
        }
    }
    false
}

fn layers(all: &Candidates) -> Vec<String> {
    let mut done = BTreeSet::new();
    let mut order = Vec::new();
    loop {
        let layer: Vec<_> = all
            .iter()
            .filter(|(id, c)| {
                !done.contains(*id) && edges(&c.manifest, all).all(|dep| done.contains(dep))
            })
            .map(|(id, _)| id.clone())
            .collect();
        if layer.is_empty() {
            return order;
        }
        done.extend(layer.iter().cloned());
        order.extend(layer);
    }
}

fn order(mut all: Candidates, skipped: &mut Vec<Skipped>) -> Vec<Candidate> {
    remove_missing(&mut all, skipped);
    let mut ids = layers(&all);
    if ids.len() != all.len() {
        let cycles: Vec<_> = all
            .keys()
            .filter(|id| in_cycle(id, &all))
            .cloned()
            .collect();
        for id in cycles {
            error!(plugin = %id, "cyclic plugin dependency");
            if let Some(c) = all.remove(&id) {
                skipped.push(c.skip(SkipReason::Cycle, "cyclic plugin dependency".into()));
            }
        }
        remove_missing(&mut all, skipped);
        ids = layers(&all);
    }
    ids.into_iter().map(|id| all.remove(&id).unwrap()).collect()
}

#[cfg(test)]
mod tests;
