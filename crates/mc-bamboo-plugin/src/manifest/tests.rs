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
    let manifest = toml::from_str("id='guard'\nname='Guard'\nversion='1.0.0'\nabi=1").unwrap();
    assert!(
        matches!(candidate(Source::Directory(dir), manifest), Err(reason) if reason == "plugin directory is not valid UTF-8")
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

fn archive_manifest(id: &str) -> String {
    format!("id = '{id}'\nname = '{id}'\nversion = '1.0.0'\nabi = {ABI_MAJOR}\n")
}

fn write_archive(p: &Packages, id: &str, manifest: &str, libraries: &[(&str, &[u8])]) -> PathBuf {
    use std::io::Write;

    let path = p.0.path().join(format!("{id}.zip"));
    let mut zip = zip::ZipWriter::new(fs::File::create(&path).unwrap());
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("plugin.toml", options).unwrap();
    zip.write_all(manifest.as_bytes()).unwrap();
    for (target, contents) in libraries {
        let name = libloading::library_filename(id);
        zip.start_file(format!("lib/{target}/{}", name.to_str().unwrap()), options)
            .unwrap();
        zip.write_all(contents).unwrap();
    }
    zip.finish().unwrap();
    path
}

#[test]
fn archive_selects_the_exact_target_and_reuses_its_cache() {
    let p = Packages::new();
    let archive = write_archive(
        &p,
        "guard",
        &archive_manifest("guard"),
        &[("other-target", b"wrong"), (crate::TARGET, b"right")],
    );
    let plugins = p.0.path().join("plugins");
    fs::create_dir(&plugins).unwrap();
    fs::rename(archive, plugins.join("guard.zip")).unwrap();

    let [first]: [Candidate; 1] = discover(&plugins).try_into().ok().unwrap();
    assert_eq!(first.dir, plugins.join("guard"));
    assert_eq!(
        first.library.parent(),
        Some(p.0.path().join(package::CACHE_DIR).as_path())
    );
    assert_eq!(fs::read(&first.library).unwrap(), b"right");
    let file = fs::File::open(&first.library).unwrap();
    let timestamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    file.set_modified(timestamp).unwrap();

    let [again]: [Candidate; 1] = discover(&plugins).try_into().ok().unwrap();
    assert_eq!(again.library, first.library);
    assert_eq!(
        again.library.metadata().unwrap().modified().unwrap(),
        timestamp
    );

    fs::write(&first.library, b"wrong").unwrap();
    let [repaired]: [Candidate; 1] = discover(&plugins).try_into().ok().unwrap();
    assert_eq!(repaired.library, first.library);
    assert_eq!(fs::read(&repaired.library).unwrap(), b"right");

    fs::write(first.dir.join("config.toml"), "saved = true").unwrap();
    let replacement = write_archive(
        &p,
        "guard",
        &archive_manifest("guard"),
        &[(crate::TARGET, b"new library")],
    );
    fs::rename(replacement, plugins.join("guard.zip")).unwrap();
    let [updated]: [Candidate; 1] = discover(&plugins).try_into().ok().unwrap();
    assert_eq!(updated.dir, first.dir);
    assert_ne!(updated.library, first.library);
    assert_eq!(fs::read(&updated.library).unwrap(), b"new library");
    assert_eq!(
        fs::read_to_string(updated.dir.join("config.toml")).unwrap(),
        "saved = true"
    );
}

#[test]
fn archive_missing_the_current_target_is_skipped() {
    let p = Packages::new();
    write_archive(
        &p,
        "guard",
        &archive_manifest("guard"),
        &[("other-target", b"library")],
    );
    assert!(p.ids().is_empty());
}

#[test]
fn archive_with_bad_manifest_or_mismatched_id_is_skipped() {
    let p = Packages::new();
    write_archive(&p, "bad", "id = [", &[(crate::TARGET, b"library")]);
    write_archive(
        &p,
        "alias",
        &archive_manifest("different"),
        &[(crate::TARGET, b"library")],
    );
    assert!(p.ids().is_empty());
}

#[test]
fn archive_conflicting_with_a_loose_plugin_skips_both() {
    let p = Packages::new();
    p.add("guard", "");
    write_archive(
        &p,
        "guard",
        &archive_manifest("guard"),
        &[(crate::TARGET, b"library")],
    );
    assert!(p.ids().is_empty());
}

#[test]
fn archive_with_a_corrupt_library_never_populates_the_cache() {
    let p = Packages::new();
    let plugins = p.0.path().join("plugins");
    fs::create_dir(&plugins).unwrap();
    let payload = b"unique original library bytes";
    let archive = write_archive(
        &p,
        "guard",
        &archive_manifest("guard"),
        &[(crate::TARGET, payload)],
    );
    let mut bytes = fs::read(&archive).unwrap();
    let index = bytes
        .windows(payload.len())
        .position(|window| window == payload)
        .unwrap();
    bytes[index] ^= 1;
    fs::write(plugins.join("guard.zip"), bytes).unwrap();

    assert!(discover(&plugins).is_empty());
    assert_eq!(
        fs::read_dir(p.0.path().join(package::CACHE_DIR))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn bundled_data_pack_is_extracted_as_one_generation() {
    use std::io::Write;
    let p = Packages::new();
    let folder = p.0.path().join("plugins");
    fs::create_dir(&folder).unwrap();
    let install = |entry: &str, data: &[u8]| {
        let path = write_archive(
            &p,
            "example",
            &archive_manifest("example"),
            &[(crate::TARGET, b"lib")],
        );
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        use zip::unstable::write::FileOptionsExt;
        let mut writer = zip::ZipWriter::new_append(file).unwrap();
        writer
            .start_file(
                "extra/private",
                zip::write::SimpleFileOptions::default().with_deprecated_encryption(b"unused"),
            )
            .unwrap();
        writer.write_all(b"opaque to the loader").unwrap();
        writer
            .start_file(entry, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data).unwrap();
        writer.finish().unwrap();
        fs::rename(path, folder.join("example.zip")).unwrap();
        discover(&folder)
    };
    let [one]: [Candidate; 1] =
        install("datapack/data/example/function/one.mcfunction", b"say one")
            .try_into()
            .ok()
            .unwrap();
    let first = one.extracted_pack.as_ref().unwrap().path();
    assert_eq!(
        fs::read(first.join("data/example/function/one.mcfunction")).unwrap(),
        b"say one"
    );
    let [two]: [Candidate; 1] = install("datapack/pack.mcmeta", b"two")
        .try_into()
        .ok()
        .unwrap();
    let second = two.extracted_pack.as_ref().unwrap().path();
    assert_eq!(fs::read(second.join("pack.mcmeta")).unwrap(), b"two");
    assert!(!second.join("data").exists());
    assert!(install("datapack/../outside", b"bad").is_empty());
    assert!(!folder.join("outside").exists());
}
