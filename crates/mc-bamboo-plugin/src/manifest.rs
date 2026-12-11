use mc_bamboo_plugin_abi::ABI_MAJOR;
use semver::{Version, VersionReq};
use serde::Deserialize;
mod package;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
};
use tracing::error;

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) struct Manifest {
    pub id: String,
    #[serde(rename = "name")]
    _name: String,
    pub version: Version,
    abi: u16,
    #[serde(default, rename = "authors")]
    _authors: Vec<String>,
    #[serde(default, rename = "description")]
    _description: String,
    #[serde(default)]
    pub dependencies: BTreeMap<String, VersionReq>,
    #[serde(default)]
    optional_dependencies: BTreeMap<String, VersionReq>,
}

pub(crate) struct Candidate {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub library: PathBuf,
    pub extracted_pack: Option<std::sync::Arc<tempfile::TempDir>>,
}

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn read(dir: &Path) -> io::Result<Option<Manifest>> {
    match fs::read_to_string(dir.join("plugin.toml")) {
        Ok(text) => toml::from_str(&text).map(Some).map_err(io::Error::other),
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

    fn path(&self) -> &Path {
        match self {
            Self::Directory(path) | Self::Archive(path, _) => path,
        }
    }
}

fn candidate(source: Source, manifest: Manifest) -> Result<Candidate, String> {
    if !valid_id(&manifest.id) || source.name() != Some(&manifest.id) {
        return Err(format!(
            "directory name or zip stem must match a valid plugin id: {}",
            manifest.id
        ));
    }
    if manifest.abi != ABI_MAJOR {
        return Err(format!(
            "requires ABI major {}, host provides {ABI_MAJOR}",
            manifest.abi
        ));
    }
    let is_archive = matches!(source, Source::Archive(..));
    let path = std::path::absolute(source.path()).map_err(|e| e.to_string())?;
    let dir = if is_archive {
        path.with_file_name(&manifest.id)
    } else {
        path.clone()
    };
    if dir.to_str().is_none() {
        return Err("plugin directory is not valid UTF-8".into());
    }
    let name = libloading::library_filename(&manifest.id);
    let (library, extracted_pack) = match source {
        Source::Directory(_) => (dir.join("lib").join(crate::TARGET).join(name), None),
        Source::Archive(_, archive) => {
            let (library, pack) = archive.install(&path, &name)?;
            fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            (library, pack.map(std::sync::Arc::new))
        }
    };
    if !library.is_file() {
        return Err(format!(
            "missing library for {}: {}",
            crate::TARGET,
            library.display()
        ));
    }
    Ok(Candidate {
        manifest,
        dir,
        library,
        extracted_pack,
    })
}

pub(crate) fn discover(plugins: &Path) -> Vec<Candidate> {
    let entries = match fs::read_dir(plugins) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(e) => {
            error!(path = %plugins.display(), %e, "cannot discover plugins");
            return Vec::new();
        }
    };
    let mut found = BTreeMap::<String, Vec<_>>::new();
    for entry in entries {
        let parsed = entry.and_then(|e| {
            let path = e.path();
            if path.is_dir() {
                return read(&path)
                    .map(|manifest| manifest.map(|m| (Source::Directory(path.clone()), m)))
                    .map_err(|e| io::Error::other(format!("{}: {e}", path.display())));
            }
            if path.extension().is_some_and(|ext| ext == "zip") && path.is_file() {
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
            Err(e) => error!(%e, "cannot read plugin manifest"),
        }
    }
    let mut candidates = BTreeMap::new();
    for (id, mut entries) in found {
        if entries.len() != 1 {
            error!(plugin = %id, "duplicate plugin id");
            continue;
        }
        let (source, manifest) = entries.pop().unwrap();
        match candidate(source, manifest) {
            Ok(c) => {
                candidates.insert(id, c);
            }
            Err(reason) => error!(plugin = %id, %reason, "skipping plugin"),
        }
    }
    order(candidates)
}

type Candidates = BTreeMap<String, Candidate>;

fn remove_missing(all: &mut Candidates) {
    loop {
        let mut skip = Vec::new();
        for (id, plugin) in all.iter() {
            for (required, version) in &plugin.manifest.dependencies {
                if !all
                    .get(required)
                    .is_some_and(|c| version.matches(&c.manifest.version))
                {
                    error!(plugin = %id, dependency = %required, %version, "missing or incompatible required plugin");
                    skip.push(id.clone());
                    break;
                }
            }
        }
        if skip.is_empty() {
            return;
        }
        for id in skip {
            all.remove(&id);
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

fn order(mut all: Candidates) -> Vec<Candidate> {
    remove_missing(&mut all);
    let mut ids = layers(&all);
    if ids.len() != all.len() {
        let cycles: Vec<_> = all
            .keys()
            .filter(|id| in_cycle(id, &all))
            .cloned()
            .collect();
        for id in cycles {
            error!(plugin = %id, "cyclic plugin dependency");
            all.remove(&id);
        }
        remove_missing(&mut all);
        ids = layers(&all);
    }
    ids.into_iter().map(|id| all.remove(&id).unwrap()).collect()
}

#[cfg(test)]
mod tests;
