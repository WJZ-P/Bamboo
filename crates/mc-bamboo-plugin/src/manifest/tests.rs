use super::*;
use tempfile::TempDir;

struct Packages(TempDir);
impl Packages {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }
    fn put(&self, dir: &str, id: &str, abi: u16, edges: &str, library: bool) {
        let dir = self.0.path().join(dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            format!("id = '{id}'\nname = '{id}'\nversion = '1.0.0'\nabi = {abi}\n{edges}"),
        )
        .unwrap();
        if library {
            let platform = dir.join("lib").join(crate::TARGET);
            fs::create_dir_all(&platform).unwrap();
            fs::write(platform.join(libloading::library_filename(id)), []).unwrap();
        }
    }
    fn add(&self, id: &str, edges: &str) {
        self.put(id, id, ABI_MAJOR, edges, true);
    }
    fn ids(&self) -> Vec<String> {
        discover(self.0.path())
            .into_iter()
            .map(|c| c.manifest.id)
            .collect()
    }
}

#[test]
fn cycles_skip_members_and_required_dependants() {
    let p = Packages::new();
    p.add("a", "[dependencies]\nb='*'");
    p.add("b", "[optional-dependencies]\na='*'");
    p.add("child", "[dependencies]\na='*'");
    p.add("other", "[optional-dependencies]\nb='*'");
    assert_eq!(p.ids(), ["other"]);
}

#[test]
fn missing_required_dependency_skips_transitive_dependants() {
    let p = Packages::new();
    p.add("a", "[dependencies]\nb='*'");
    p.add("b", "[dependencies]\ngone='*'");
    assert!(p.ids().is_empty());
}

#[test]
fn incompatible_required_version_is_missing() {
    let p = Packages::new();
    p.add("a", "[dependencies]\nb='>=2'");
    p.add("b", "");
    assert_eq!(p.ids(), ["b"]);
}

#[test]
fn optional_dependency_only_orders_a_matching_installed_plugin() {
    let p = Packages::new();
    p.add("a", "[optional-dependencies]\nz='*'\nmissing='*'");
    p.add("z", "");
    assert_eq!(p.ids(), ["z", "a"]);
}

#[test]
fn sorts_whole_layers_in_byte_order() {
    let p = Packages::new();
    p.add("z", "");
    p.add("c", "");
    p.add("a", "[dependencies]\nc='*'");
    p.add("b", "");
    p.add("d", "[dependencies]\nz='*'");
    assert_eq!(p.ids(), ["b", "c", "z", "a", "d"]);
}

#[test]
fn duplicate_id_rejects_both_directories() {
    let p = Packages::new();
    p.put("alias", "guard", ABI_MAJOR, "", true);
    p.add("guard", "");
    assert!(p.ids().is_empty());
}

#[test]
fn directory_name_must_match_id() {
    let p = Packages::new();
    p.put("alias", "guard", ABI_MAJOR, "", true);
    assert!(p.ids().is_empty());
}

#[test]
fn manifest_abi_must_match() {
    let p = Packages::new();
    p.put("guard", "guard", ABI_MAJOR + 1, "", true);
    assert!(p.ids().is_empty());
}

#[test]
fn library_must_exist_under_the_exact_target() {
    let p = Packages::new();
    p.put("guard", "guard", ABI_MAJOR, "", false);
    let wrong = p.0.path().join("guard/lib/other-target");
    fs::create_dir_all(&wrong).unwrap();
    fs::write(wrong.join(libloading::library_filename("guard")), []).unwrap();
    assert!(p.ids().is_empty());
}

#[cfg(unix)]
#[test]
fn directory_with_invalid_utf8_cannot_load() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let root = tempfile::tempdir().unwrap();
    let dir = root
        .path()
        .join(OsStr::from_bytes(b"bad\xff"))
        .join("guard");
    let manifest = toml::from_str("id='guard'\nname='Guard'\nversion='1.0.0'\nabi=0").unwrap();
    assert!(
        matches!(candidate(dir, manifest), Err(reason) if reason == "plugin directory is not valid UTF-8")
    );
}

#[test]
fn no_packages_means_no_table_and_no_log_events() {
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(|| -> std::io::Sink { panic!("unexpected log event") })
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("plugins");
        assert!(crate::discover(&dir).is_none());
        fs::create_dir(&dir).unwrap();
        assert!(crate::discover(&dir).is_none());
        fs::write(dir.join("readme.txt"), []).unwrap();
        fs::create_dir(dir.join("unrelated")).unwrap();
        assert!(crate::discover(&dir).is_none());
    });
}
