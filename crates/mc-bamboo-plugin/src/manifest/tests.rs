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
fn reports_declared_dependencies_even_if_resolution_skips_the_package() {
    let p = Packages::new();
    p.add("a", "");
    p.add("b", "");
    p.add(
        "bridge",
        "[dependencies]\nb='*'\na='>=1'\n[optional-dependencies]\naddon='^2.3'",
    );
    p.add("needs", "[dependencies]\nmissing='>=2'");
    let infos = crate::scan(p.0.path());
    let plugin = |name: &str| infos.iter().find(|info| info.id == name).unwrap();
    assert_eq!(plugin("bridge").state, PluginState::Ready);
    assert_eq!(
        plugin("bridge")
            .dependencies
            .iter()
            .map(|d| (d.id.as_str(), d.requirement.as_str(), d.optional))
            .collect::<Vec<_>>(),
        [
            ("a", ">=1", false),
            ("b", "*", false),
            ("addon", "^2.3", true)
        ]
    );
    assert!(plugin("a").dependencies.is_empty());
    assert!(matches!(
        plugin("needs").state,
        PluginState::Skipped {
            reason: SkipReason::Dependency,
            ..
        }
    ));
    let skipped = &plugin("needs").dependencies;
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].id, "missing");
    let live = crate::discover_all(p.0.path()).report.unwrap().snapshot();
    for info in live {
        assert_eq!(info.dependencies, plugin(info.id.as_str()).dependencies);
    }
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
fn a_misnamed_copy_does_not_take_the_real_plugin_down() {
    let p = Packages::new();
    p.put("alias", "guard", ABI_MAJOR, "", true);
    p.add("guard", "");
    assert_eq!(p.ids(), ["guard"]);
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
    let timestamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    // Setting timestamps on Windows requires a writable handle. Close it
    // before the cache is replaced later in this test.
    fs::OpenOptions::new()
        .write(true)
        .open(&first.library)
        .unwrap()
        .set_modified(timestamp)
        .unwrap();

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
        &archive_manifest("Not an id"),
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

fn states(infos: &[PluginInfo]) -> Vec<(&str, PluginState)> {
    infos
        .iter()
        .map(|info| (info.id.as_str(), info.state.clone()))
        .collect()
}

fn skipped(reason: SkipReason, detail: &str) -> PluginState {
    PluginState::Skipped {
        reason,
        detail: detail.to_owned(),
    }
}

#[test]
fn every_skipped_package_is_reported_with_its_reason() {
    let p = Packages::new();
    p.add("a", "[dependencies]\nb='*'");
    p.add("b", "[dependencies]\na='*'");
    p.add("needs", "[dependencies]\ngone='>=2'");
    p.put("future", "future", ABI_MAJOR + 1, "", true);
    p.put("nolib", "nolib", ABI_MAJOR, "", false);
    p.put("alias", "named", ABI_MAJOR, "", true);
    p.put("twin", "dup", ABI_MAJOR, "", true);
    p.put("dup", "dup", ABI_MAJOR, "", true);
    fs::create_dir_all(p.0.path().join("broken")).unwrap();
    fs::write(p.0.path().join("broken/plugin.toml"), "id = [").unwrap();
    // 空的库文件打不开：走到 on_load 之前就失败。 / An empty library cannot be opened.
    p.add("empty", "");

    let discovery = crate::discover_all(p.0.path());
    // 一个都没装上，表还在：`/plugins` 才说得出原因。 / The empty table lets `/plugins` say why.
    assert!(discovery.hooks.unwrap().plugins().is_empty());
    let report = discovery.report.unwrap();
    assert!(!report.any_loaded());
    let infos = report.snapshot();
    let states = states(&infos);
    let target = crate::TARGET;
    let nolib =
        p.0.path()
            .join("nolib")
            .join("lib")
            .join(target)
            .join(libloading::library_filename("nolib"));
    // 名字对的那份会去装，另一份说清楚已经有了。 / The well-named one is tried, the other told.
    assert_eq!((states[0].0, states[1].0), ("dup", "empty"));
    assert!(
        matches!(
            &states[1].1,
            PluginState::Skipped {
                reason: SkipReason::LoadFailed,
                ..
            }
        ),
        "{states:?}"
    );
    assert_eq!(
        states[2..],
        [
            ("a", skipped(SkipReason::Cycle, "cyclic plugin dependency")),
            ("b", skipped(SkipReason::Cycle, "cyclic plugin dependency")),
            ("broken", states[4].1.clone()),
            (
                "dup",
                skipped(
                    SkipReason::DuplicateId,
                    "another package also declares the id dup"
                )
            ),
            (
                "future",
                skipped(
                    SkipReason::Abi,
                    &format!(
                        "requires ABI major {}, host provides {ABI_MAJOR}",
                        ABI_MAJOR + 1
                    )
                )
            ),
            (
                "named",
                skipped(
                    SkipReason::Manifest,
                    "the id must be a valid plugin id and match the directory name: named"
                )
            ),
            (
                "needs",
                skipped(SkipReason::Dependency, "requires gone >=2")
            ),
            (
                "nolib",
                skipped(
                    SkipReason::MissingLibrary,
                    &format!("missing library for {target}: {}", nolib.display())
                )
            ),
        ]
    );
    assert!(matches!(
        &states[4].1,
        PluginState::Skipped {
            reason: SkipReason::Manifest,
            ..
        }
    ));
    assert_eq!(
        infos[5].facts,
        Some(crate::PluginFacts::DuplicateId {
            other: "dup".into(),
            other_version: "1.0.0".into(),
        })
    );
    let future = &infos[6];
    assert_eq!(
        (
            future.name.as_str(),
            future.version.as_str(),
            future.abi.clone()
        ),
        ("future", "1.0.0", (ABI_MAJOR + 1).to_string())
    );
    assert_eq!(
        future.source,
        PluginSource::Directory {
            path: p.0.path().join("future")
        }
    );
}

#[test]
fn scanning_reads_manifests_without_extracting_or_creating_anything() {
    let p = Packages::new();
    let plugins = p.0.path().join("plugins");
    fs::create_dir(&plugins).unwrap();
    for (id, target) in [("packed", crate::TARGET), ("foreign", "other-target")] {
        let archive = write_archive(&p, id, &archive_manifest(id), &[(target, b"library")]);
        fs::rename(archive, plugins.join(format!("{id}.zip"))).unwrap();
    }
    {
        use std::io::Write;
        let file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(plugins.join("packed.zip"))
            .unwrap();
        let mut writer = zip::ZipWriter::new_append(file).unwrap();
        writer
            .start_file(
                "datapack/pack.mcmeta",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        writer.write_all(b"{}").unwrap();
        writer.finish().unwrap();
    }
    let loose = plugins.join("loose");
    fs::create_dir(&loose).unwrap();
    fs::write(loose.join("plugin.toml"), archive_manifest("loose")).unwrap();
    let platform = loose.join("lib").join(crate::TARGET);
    fs::create_dir_all(&platform).unwrap();
    fs::write(platform.join(libloading::library_filename("loose")), []).unwrap();

    let infos = crate::scan(&plugins);
    assert_eq!(
        states(&infos),
        [
            ("loose", PluginState::Ready),
            ("packed", PluginState::Ready),
            (
                "foreign",
                skipped(
                    SkipReason::MissingLibrary,
                    &format!("missing library for {}", crate::TARGET)
                )
            ),
        ]
    );
    assert_eq!(
        infos[1].source,
        PluginSource::Archive {
            path: plugins.join("packed.zip"),
            target: crate::TARGET,
        }
    );
    // 随附的数据包只看有没有，不解压。 / Bundled packs are detected without extracting.
    let packs: Vec<_> = infos.iter().map(|info| info.datapack.as_deref()).collect();
    assert_eq!(packs, [None, Some("plugin/packed"), None]);
    assert!(!p.0.path().join(package::CACHE_DIR).exists());
    assert!(!plugins.join("packed").exists());
}

#[test]
fn no_packages_means_no_report() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("plugins");
    let empty = crate::discover_all(&dir);
    assert!(empty.hooks.is_none() && empty.report.is_none());
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("readme.txt"), []).unwrap();
    let empty = crate::discover_all(&dir);
    assert!(empty.hooks.is_none() && empty.report.is_none());
    assert!(crate::scan(&dir).is_empty());
}

#[test]
fn dev_state_of_loaded_plugins_is_removed_and_failed_ones_keep_theirs() {
    let p = Packages::new();
    let state = p.0.path().join(crate::DEV_STATE_DIR);
    fs::create_dir(&state).unwrap();
    fs::write(state.join(crate::DEV_STATE_MARKER), []).unwrap();
    fs::write(state.join("done.bin"), b"1").unwrap();
    fs::write(state.join("failed.bin"), b"2").unwrap();
    let carried = crate::dev::State::open(p.0.path());
    carried.consumed("done");
    carried.finish();
    let left: Vec<_> = fs::read_dir(&state)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(left, ["failed.bin"]);

    fs::remove_file(state.join("failed.bin")).unwrap();
    crate::dev::State::open(p.0.path()).finish();
    assert!(!state.exists(), "an empty state directory is removed");
}

#[test]
fn host_and_sdk_agree_on_dev_state_names() {
    assert_eq!(crate::DEV_STATE_DIR, bamboo_plugin::DEV_STATE_DIR);
    assert_eq!(crate::DEV_STATE_MARKER, bamboo_plugin::DEV_STATE_MARKER);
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

/// 写错的键说出是哪一个、想写的多半是什么；仓库里自己的清单一行提醒也没有。
/// A misspelt key is named together with what was probably meant, and the manifests of this
/// repository cause no warning at all.
#[test]
fn unknown_keys_are_reported_with_the_key_that_was_meant() {
    #[derive(Clone, Default)]
    struct Log(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl io::Write for Log {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let told = |work: &mut dyn FnMut()| {
        log.0.lock().unwrap().clear();
        work();
        String::from_utf8(log.0.lock().unwrap().clone()).unwrap()
    };
    let _guard = tracing::subscriber::set_default(subscriber);

    let p = Packages::new();
    p.add("typo", "icon = 'a.png'\n[dependancies]\ngone = '*'");
    let text = told(&mut || assert_eq!(p.ids(), ["typo"]));
    let line = |key: &str| {
        let mut lines = text
            .lines()
            .filter(|line| line.contains(&format!("unknown key \"{key}\"")));
        let line = lines
            .next()
            .unwrap_or_else(|| panic!("{key} is missing: {text}"));
        assert_eq!(lines.next(), None, "{text}");
        assert!(line.contains("WARN") && line.contains("typo"), "{line}");
        assert!(
            line.contains("the known keys are id, name, version"),
            "{line}"
        );
        line
    };
    assert!(line("dependancies").contains("did you mean \"dependencies\""));
    assert!(!line("icon").contains("did you mean"));

    for (wrong, right) in [
        ("optional_dependencies", Some("optional-dependencies")),
        ("Dependencies", Some("dependencies")),
        ("dependency", Some("dependencies")),
        ("author", Some("authors")),
        ("api", Some("abi")),
        ("desc", None),
        ("website", None),
    ] {
        assert_eq!(meant(wrong), right, "{wrong}");
    }

    // 列出来的键都真的有人读：给个不对的类型就读不成。
    // Every listed key is really read: a value of the wrong type fails.
    let base = |key: &str| {
        KEYS.iter()
            .take(4)
            .filter(|known| **known != key)
            .map(|known| match *known {
                "abi" => "abi = 1\n".to_owned(),
                "version" => "version = '1.0.0'\n".to_owned(),
                known => format!("{known} = 'a'\n"),
            })
            .collect::<String>()
    };
    assert!(Manifest::parse(&base(""), Path::new("a")).is_ok());
    for key in KEYS {
        let text = format!("{}{key} = [[1]]\n", base(key));
        assert!(Manifest::parse(&text, Path::new("a")).is_err(), "{key}");
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut manifests = vec![root.join("tools/plugin-template")];
    for parent in ["plugins", "tools/mc-bamboo-plugin-example/examples"] {
        if let Ok(entries) = fs::read_dir(root.join(parent)) {
            manifests.extend(entries.flatten().map(|entry| entry.path()));
        }
    }
    let text = told(&mut || {
        for dir in &manifests {
            if dir.is_dir() {
                read(dir).unwrap();
            }
        }
    });
    assert_eq!(text, "");
}
