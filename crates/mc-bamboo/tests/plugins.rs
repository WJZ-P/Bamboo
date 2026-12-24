mod support;

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

fn build_guard() -> PathBuf {
    let output = Command::new(env!("CARGO"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args([
            "build",
            "--locked",
            "--offline",
            "-p",
            "mc-bamboo-plugin-example",
            "--message-format=json",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let name = library_name("guard");
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .find_map(|line| {
            let message: serde_json::Value = serde_json::from_str(line).ok()?;
            message["filenames"]
                .as_array()?
                .iter()
                .filter_map(|v| v.as_str().map(PathBuf::from))
                .find(|p| p.file_name().is_some_and(|s| s == name.as_str()))
        })
        .expect("missing compiled guard library")
}

fn library_name(id: &str) -> String {
    format!(
        "{}{id}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

fn install(root: &Path, id: &str, library: &Path) {
    let dir = root.join("plugins").join(id);
    let platform = dir.join("lib").join(mc_bamboo_plugin::TARGET);
    fs::create_dir_all(&platform).unwrap();
    fs::copy(library, platform.join(library_name(id))).unwrap();
    fs::write(dir.join("plugin.toml"), manifest(id)).unwrap();
}

fn manifest(id: &str) -> String {
    include_str!("../../../tools/mc-bamboo-plugin-example/plugin.toml")
        .replace("id = \"guard\"", &format!("id = \"{id}\""))
}

fn install_archive(root: &Path, id: &str, library: &Path) {
    let path = root.join("plugins").join(format!("{id}.zip"));
    let mut archive = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    archive.start_file("plugin.toml", options).unwrap();
    archive.write_all(manifest(id).as_bytes()).unwrap();
    archive
        .start_file(
            format!("lib/{}/{}", mc_bamboo_plugin::TARGET, library_name(id)),
            options,
        )
        .unwrap();
    io::copy(&mut fs::File::open(library).unwrap(), &mut archive).unwrap();
    archive.finish().unwrap();
}

/// 起一次真服务端，喂完命令等它退出，返回日志。
/// Runs the real server once, feeds it commands, waits for it to exit and returns the log.
fn serve(dir: &Path, commands: &str) -> String {
    fs::write(
        dir.join("server.properties"),
        "online-mode=false\nlevel-type=minecraft:flat\nlevel-seed=0\n",
    )
    .unwrap();
    let stderr = dir.join("stderr.txt");
    let mut child = support::ServerProcess(
        Command::new(env!("CARGO_BIN_EXE_bamboo"))
            .args(["127.0.0.1:0", "--server-dir"])
            .arg(dir)
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(fs::File::create(&stderr).unwrap())
            .spawn()
            .unwrap(),
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(commands.as_bytes())
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("server shutdown timed out");
        }
        thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{}", fs::read_to_string(stderr).unwrap());
    fs::read_to_string(dir.join("logs/latest.log")).unwrap()
}

/// 去掉 `panicked at 文件:行:列`，留下说了什么。 / Drops the file, line and column of a panic.
fn without_place(line: &str) -> String {
    match line.split_once("panicked at ") {
        Some((head, rest)) => {
            let what = rest.split_once(": ").map_or(rest, |(_, what)| what);
            format!("{head}panicked at: {what}")
        }
        None => line.to_owned(),
    }
}

/// 唯一的插件没装上：服务器照常开，命令还在，日志和控制台都说清原因。
/// The only plugin fails to load: the server runs, the command is there, and both the log and the
/// console give the reason.
#[test]
fn the_only_plugin_failing_still_leaves_the_plugins_command() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let plugin = dir.join("plugins/ore");
    fs::create_dir_all(&plugin).unwrap();
    fs::write(plugin.join("plugin.toml"), manifest("ore")).unwrap();
    fs::write(dir.join("plugins/EssentialsX.jar"), "PK").unwrap();
    let logs = serve(dir, "plugins\nstop\n");
    for text in [
        "插件：1 个里有 1 个没装上：ore",
        "Plugins: 1 of 1 did not load: ore",
        "plugins/EssentialsX.jar",
        "插件：在跑 0，没装上 1",
        "  [没装上] ore",
        "  [not loaded] ore",
        "  [no plugin] EssentialsX.jar",
    ] {
        assert!(logs.contains(text), "{text}\n{logs}");
    }
}

#[test]
fn dynamic_plugins_survive_an_enable_panic_and_save_the_world() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let lib = build_guard();
    for id in ["last", "guard", "broken"] {
        install(dir, id, &lib);
    }
    install_archive(dir, "packed", &lib);
    fs::write(
        dir.join("plugins/broken/config.toml"),
        "panic_on_enable = true\n",
    )
    .unwrap();
    let logs = serve(dir, "stop\n");
    let lifecycle: Vec<_> = logs
        .lines()
        .filter_map(|line| line.find("plugin::").map(|p| &line[p..]))
        .map(without_place)
        .collect();
    assert_eq!(
        lifecycle,
        [
            "plugin::broken: guard loaded",
            "plugin::guard: guard loaded",
            "plugin::last: guard loaded",
            "plugin::packed: guard loaded",
            "plugin::broken: panicked at: guard panic_on_enable",
            "plugin::guard: guard enabled",
            "plugin::last: guard enabled",
            "plugin::packed: guard enabled",
            "plugin::packed: guard disabled",
            "plugin::last: guard disabled",
            "plugin::guard: guard disabled",
        ],
        "{logs}"
    );
    assert!(
        logs.lines().any(|l| l.contains("plugin disabled")
            && l.contains("broken")
            && l.contains("on_enable"))
    );
    assert!(dir.join("plugins/packed").is_dir());
    // 散装的库也从缓存里打开，好让原文件随时能换；每个插件一份，免得共用全局变量。
    // Loose libraries open from the cache too, so the originals can be replaced at any time.
    // Each plugin has its own copy, or they would share their globals.
    assert_eq!(fs::read_dir(dir.join(".plugin-cache")).unwrap().count(), 4);
    assert!(dir.join("world/level.dat").is_file());
}
