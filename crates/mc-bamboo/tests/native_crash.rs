//! 原生插件踩坏地址：进程照样按信号退出，但留下是谁、在哪个回调里；下次开服说出来。真的编一个 C 插件。
//! A native plugin touching a bad address: the process still ends by the signal but leaves behind
//! who it was and in which callback, and the next start says so. Compiles a real C plugin.
#![cfg(unix)]
mod support;

use std::{
    fs,
    io::Write as _,
    os::unix::process::ExitStatusExt as _,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    thread,
    time::{Duration, Instant},
};

const PLUGIN: &str = r#"
#include "bamboo_plugin.h"
#include <stdlib.h>
#include <string.h>

static const BambooHostTable *host;
static BambooStr str(const char *text) {
    BambooStr value = { (const uint8_t *)text, strlen(text) };
    return value;
}
static BambooStatus boom(BambooHandle player, BambooStr args, uint64_t user) {
    (void)player;
    if (user == 1) abort();
    *(volatile int *)(8 + args.len * 0) = 1;
    return BAMBOO_OK;
}
static BambooStatus load(const BambooHostTable *table, const BambooLoadInfo *info) {
    (void)info;
    host = table;
    BambooStatus status = host->command(str("boom"), 0, boom, 0);
    return status != BAMBOO_OK ? status : host->command(str("quit"), 0, boom, 1);
}
static BambooStatus nothing(void) { return BAMBOO_OK; }

__attribute__((visibility("default"))) const BambooPluginDescriptor *bamboo_plugin_v1(void) {
    static const BambooPluginDescriptor plugin = {
        sizeof(BambooPluginDescriptor), BAMBOO_ABI_MAJOR, 0, load, nothing, nothing };
    return &plugin;
}
"#;

fn install(root: &Path) {
    let dir = root.join("plugins/c_boom");
    let platform = dir.join("lib").join(mc_bamboo_plugin::TARGET);
    fs::create_dir_all(&platform).unwrap();
    let source = root.join("c_boom.c");
    fs::write(&source, PLUGIN).unwrap();
    let library = format!("libc_boom{}", std::env::consts::DLL_SUFFIX);
    let include = Path::new(env!("CARGO_MANIFEST_DIR")).join("../mc-bamboo-plugin-abi/include");
    let built = Command::new("cc")
        .args([
            "-std=c11", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared", "-I",
        ])
        .arg(include)
        .arg(&source)
        .arg("-o")
        .arg(platform.join(library))
        .output()
        .expect("这个测试要有 C 编译器 / this test needs a C compiler");
    let errors = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{errors}");
    let manifest = "id = 'c_boom'\nname = 'C Boom'\nversion = '1.0.0'\nabi = 1\n";
    fs::write(dir.join("plugin.toml"), manifest).unwrap();
}

/// 开服，在控制台打一行，等它退出。返回退出状态和标准错误。
/// Start, type one line into the console and wait for the end.
fn run(root: &Path, line: &str) -> (ExitStatus, String) {
    let errors = root.join("stderr.txt");
    let mut server = support::ServerProcess(
        Command::new(env!("CARGO_BIN_EXE_bamboo"))
            .args(["127.0.0.1:0", "--server-dir"])
            .arg(root)
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(fs::File::create(&errors).unwrap())
            .spawn()
            .unwrap(),
    );
    let mut console = server.stdin.take().unwrap();
    writeln!(console, "{line}").unwrap();
    let deadline = Instant::now() + Duration::from_secs(90);
    let status = loop {
        if let Some(status) = server.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "the server did not end");
        thread::sleep(Duration::from_millis(50));
    };
    (status, fs::read_to_string(errors).unwrap())
}

fn reports(root: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(root.join("crash-reports")).unwrap();
    let mut paths: Vec<_> = entries.map(|entry| entry.unwrap().path()).collect();
    paths.sort();
    paths
}

#[test]
fn a_crash_in_native_code_names_its_plugin_and_still_ends_by_the_signal() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fs::write(
        root.join("server.properties"),
        "online-mode=false\nlevel-type=minecraft:flat\nlevel-seed=0\n",
    )
    .unwrap();
    install(root);

    // SIGSEGV 是 11；macOS 对没有映射的地址也可能报 SIGBUS。
    // SIGSEGV is 11; macOS may report SIGBUS for an unmapped address.
    let (status, errors) = run(root, "c_boom:boom");
    let signal = status
        .signal()
        .unwrap_or_else(|| panic!("{status}: {errors}"));
    assert!([11, 7, 10].contains(&signal), "{status}");
    assert!(
        errors.contains("当时正在运行插件 c_boom 的 command"),
        "{errors}"
    );
    let left = reports(root);
    let [note] = &left[..] else {
        panic!("{left:?}");
    };
    let text = fs::read_to_string(note).unwrap();
    for part in [
        "@ 0x8\n",
        "It was running plugin c_boom, callback command",
        "\nPlugins loaded: c_boom\n",
        "\nBuild: Bamboo ",
    ] {
        assert!(text.contains(part), "missing {part:?}: {text}");
    }

    // `abort` 也一样；开服先收走上一份。 / `abort` too, and the start picks up the first report.
    let (status, errors) = run(root, "c_boom:quit");
    assert_eq!(status.signal(), Some(6), "{errors}");
    assert!(errors.contains("SIGABRT"), "{errors}");
    let log = fs::read_to_string(root.join("logs/latest.log")).unwrap();
    assert!(
        log.contains("上次服务器是在插件 c_boom 的 command 里崩掉的"),
        "{log}"
    );
    assert!(log.contains("Last time the server crashed inside plugin c_boom, in command"));

    let (status, errors) = run(root, "stop");
    assert!(status.success(), "{errors}");
    let named = reports(root);
    assert_eq!(named.len(), 2, "{named:?}");
    for path in named {
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with("crash-") && name.ends_with("-server.txt"),
            "{name}"
        );
    }

    // 好好停下以后不再提。 / After a proper stop it is not mentioned again.
    let (status, _) = run(root, "stop");
    assert!(status.success());
    let log = fs::read_to_string(root.join("logs/latest.log")).unwrap();
    assert!(!log.contains("上次服务器"), "{log}");
}
