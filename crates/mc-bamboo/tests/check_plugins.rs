//! Exercise the read-only CLI path, not the loader. All packages are temporary.
use mc_bamboo_plugin::{TARGET, abi::ABI_MAJOR};
use std::{
    collections::BTreeMap,
    env::consts::{DLL_PREFIX, DLL_SUFFIX},
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
};

fn archive(plugins: &Path, id: &str, abi: u16, target: &str, dependencies: &str) {
    let file = fs::File::create(plugins.join(format!("{id}.zip"))).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("plugin.toml", options).unwrap();
    writeln!(
        zip,
        "id='{id}'\nname='{id}'\nversion='1.0.0'\nabi={abi}\n{dependencies}"
    )
    .unwrap();
    zip.start_file(
        format!("lib/{target}/{DLL_PREFIX}{id}{DLL_SUFFIX}"),
        options,
    )
    .unwrap();
    // A real load would fail, but presence is enough for an offline scan.
    zip.write_all(b"not a dynamic library").unwrap();
    zip.finish().unwrap();
}

// Include empty directories: even an empty cache, data directory or logs/ is a write.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut tree = BTreeMap::new();
    let mut pending = vec![root.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path.clone());
                tree.insert(path, None);
            } else {
                tree.insert(path.clone(), Some(fs::read(path).unwrap()));
            }
        }
    }
    tree
}

fn check(server: &Path, success: bool) -> String {
    // Keep the process working directory separate from the selected server.
    let workspace = server.parent().unwrap();
    let before = snapshot(workspace);
    let output = Command::new(env!("CARGO_BIN_EXE_bamboo"))
        .current_dir(workspace)
        .arg("--server-dir")
        .arg(server)
        .arg("--check-plugins")
        .output()
        .unwrap();
    assert_eq!(output.status.success(), success, "{output:?}");
    assert_eq!(snapshot(workspace), before, "preflight wrote to disk");
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn missing_plugins_is_empty_but_invalid_directories_fail() {
    let temp = tempfile::tempdir().unwrap();
    let server = temp.path().join("server");
    check(&server, false);
    let file = temp.path().join("not-a-directory");
    fs::write(&file, "file").unwrap();
    check(&file, false);
    fs::create_dir(&server).unwrap();
    assert!(check(&server, true).contains("0 ready, 0 skipped. No libraries loaded."));
    fs::write(server.join("plugins"), "file").unwrap();
    check(&server, false);
}

#[test]
fn archive_is_ready_without_extraction_or_loading() {
    let temp = tempfile::tempdir().unwrap();
    let server = temp.path().join("test server");
    let plugins = server.join("plugins");
    fs::create_dir_all(&plugins).unwrap();
    archive(&plugins, "base", ABI_MAJOR, TARGET, "");
    archive(
        &plugins,
        "packed",
        ABI_MAJOR,
        TARGET,
        "[dependencies]\nbase='>=1'\n[optional-dependencies]\nextra='^2.3'",
    );
    let output = check(&server, true);
    assert!(
        output.contains(&format!("[ready] packed 1.0.0 ({TARGET})")),
        "{output}"
    );
    assert!(output.contains("requires base >=1"), "{output}");
    assert!(output.contains("optional extra ^2.3"), "{output}");
    assert!(
        output.contains("2 ready, 0 skipped. No libraries loaded."),
        "{output}"
    );
}

#[test]
fn skipped_plugins_fail_the_check_but_report_all_packages() {
    let temp = tempfile::tempdir().unwrap();
    let server = temp.path().join("server");
    let plugins = server.join("plugins");
    fs::create_dir_all(plugins.join("broken")).unwrap();
    fs::write(plugins.join("broken/plugin.toml"), "id = [").unwrap();
    archive(&plugins, "valid", ABI_MAJOR, TARGET, "");
    archive(&plugins, "wrongabi", ABI_MAJOR + 1, TARGET, "");
    archive(&plugins, "foreign", ABI_MAJOR, "other-platform", "");
    archive(
        &plugins,
        "needs",
        ABI_MAJOR,
        TARGET,
        "[dependencies]\nmissing='>=2'",
    );
    fs::write(plugins.join("EssentialsX.jar"), "PK").unwrap();
    let output = check(&server, false);
    for expected in [
        "[ready] valid 1.0.0",
        "[skipped: Manifest] broken",
        "[skipped: Abi] wrongabi",
        "[skipped: MissingLibrary] foreign",
        "[skipped: Dependency] needs",
        "requires missing >=2",
        "1 ready, 4 skipped. No libraries loaded.",
        // 给服主看的说法，和放错的文件。 / The owner's wording, and a misplaced file.
        "[not a plugin] EssentialsX.jar",
        "missing",
        "插件",
    ] {
        assert!(output.contains(expected), "missing {expected:?}: {output}");
    }
}
