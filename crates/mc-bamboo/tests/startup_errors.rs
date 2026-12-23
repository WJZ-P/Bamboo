//! 真的启动编好的 `bamboo`：配置写坏、端口被占用时要起不来，最后一行说清怎么办。
//!
//! Starts the real `bamboo`: with a broken settings file or a port in use it must refuse to
//! start, and its last line must say what to do.

mod support;

use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// 启动失败时的最后一行。 / The last line of a start that failed.
fn failure(directory: &Path, args: &[&str]) -> String {
    let text = failure_text(directory, args);
    text.lines().last().unwrap().to_owned()
}

fn failure_text(directory: &Path, args: &[&str]) -> String {
    let mut server = Command::new(env!("CARGO_BIN_EXE_bamboo"))
        .arg("--server-dir")
        .arg(directory)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 没有拒绝启动的话它会一直开着，不能陪它等下去。
    // Had it started after all, it would run forever.
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = server.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            server.kill().unwrap();
            server.wait().unwrap();
            panic!("the server started instead of refusing");
        }
        thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(status.code(), Some(1));
    let mut text = String::new();
    let mut stderr = server.stderr.take().unwrap();
    stderr.read_to_string(&mut text).unwrap();
    text
}

#[test]
fn a_broken_settings_file_stops_the_start() {
    let folder = tempfile::tempdir().unwrap();
    let properties = "level-name=home\nserver-port=26410\n";
    let toml = "forwarding = \"modern\"\nforwarding_secret = \"abc\nisland_threads = 3\n";
    let [properties_file, toml_file] =
        ["server.properties", "bamboo.toml"].map(|name| folder.path().join(name));
    fs::write(&properties_file, properties).unwrap();
    fs::write(&toml_file, toml).unwrap();
    let line = failure(folder.path(), &[]);
    for part in [
        toml_file.to_str().unwrap(),
        "第 2 行",
        "forwarding_secret",
        "文件没有改动",
    ] {
        assert!(line.contains(part), "{part} / {line}");
    }
    assert!(!line.contains("abc") && !line.contains("Custom"), "{line}");
    assert_eq!(fs::read_to_string(properties_file).unwrap(), properties);
    assert_eq!(fs::read_to_string(toml_file).unwrap(), toml);
    assert!(!folder.path().join("home").exists());
}

/// 同一个目录已经有一台在跑：第二台说清楚就走，第一台的日志一行不少、还在原来的文件里。
///
/// With a server already running in the directory a second one says so and leaves; the log of
/// the first loses no line and stays in the same file.
#[test]
fn a_directory_in_use_is_left_alone() {
    let folder = tempfile::tempdir().unwrap();
    let logs = folder.path().join("logs");
    fs::write(
        folder.path().join("server.properties"),
        "online-mode=false\nlevel-type=minecraft:flat\nlevel-seed=0\n",
    )
    .unwrap();
    let mut first = support::ServerProcess(
        Command::new(env!("CARGO_BIN_EXE_bamboo"))
            .arg("--server-dir")
            .arg(folder.path())
            .arg("127.0.0.1:0")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let wait_for = |text: &str| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let log = fs::read_to_string(logs.join("latest.log")).unwrap_or_default();
            if log.contains(text) {
                return log;
            }
            assert!(Instant::now() < deadline, "no {text} in {log}");
            thread::sleep(Duration::from_millis(50));
        }
    };
    let before = wait_for("Bamboo is listening");

    let text = failure_text(folder.path(), &["127.0.0.1:0"]);
    let shown = folder.path().to_str().unwrap();
    for part in ["已经在别处开着了", "already open in another Bamboo", shown] {
        assert!(text.contains(part), "{part} / {text}");
    }
    assert!(!text.contains("InUse"), "{text}");

    let stdin = first.stdin.as_mut().unwrap();
    stdin.write_all(b"say still here\nstop\n").unwrap();
    let after = wait_for("Bamboo stopped");
    assert!(
        after.starts_with(&before) && after.contains("still here"),
        "{after}"
    );
    let names: Vec<_> = fs::read_dir(&logs)
        .unwrap()
        .map(|file| file.unwrap().file_name())
        .collect();
    assert_eq!(names, ["latest.log"], "没有归档掉正在写的那份");
}

#[test]
fn a_port_in_use_says_which_and_where_to_change_it() {
    let folder = tempfile::tempdir().unwrap();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let file = folder.path().join("server.properties");
    fs::write(&file, format!("server-ip=127.0.0.1\nserver-port={port}\n")).unwrap();
    let line = failure(folder.path(), &[]);
    for part in [
        format!("端口 {port} 已经被占用"),
        "Minecraft".to_owned(),
        format!("{} 里的 server-port", file.display()),
    ] {
        assert!(line.contains(&part), "{part} / {line}");
    }
    let line = failure(folder.path(), &[&format!("127.0.0.1:{port}")]);
    assert!(line.contains("命令行"), "{line}");
}

/// 代理转发写错不能当成没开：离线模式的后端会让人直接冒名进来。
///
/// A mistake in proxy forwarding must not count as off: an offline-mode backend would let anyone
/// in under any name.
#[test]
fn a_mistake_in_proxy_forwarding_stops_the_start() {
    for (toml, says) in [
        ("forwarding = \"velocity\"\n", "只能写"),
        ("forwarding = \"modern\"\n", "forwarding_secret 没有填"),
    ] {
        let folder = tempfile::tempdir().unwrap();
        fs::write(
            folder.path().join("server.properties"),
            "server-port=26410\nonline-mode=false\n",
        )
        .unwrap();
        let file = folder.path().join("bamboo.toml");
        fs::write(&file, toml).unwrap();
        let line = failure(folder.path(), &[]);
        for part in [file.to_str().unwrap(), "第 1 行", says, "文件没有改动"] {
            assert!(line.contains(part), "{part} / {line}");
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), toml);
        assert!(!folder.path().join("world").exists());
    }
}

/// 存档里夹着旧版本的区块：不启动，最后一行说清有几个、在哪、怎么升级，存档一个字节都不动。
///
/// A save with a chunk of an older version does not start; the last line says how many, where and
/// how to upgrade, and the save keeps every byte.
#[test]
fn chunks_of_an_older_version_stop_the_start() {
    let folder = tempfile::tempdir().unwrap();
    fs::write(
        folder.path().join("server.properties"),
        "server-ip=127.0.0.1\nserver-port=26411\n",
    )
    .unwrap();
    let region = folder
        .path()
        .join("world/dimensions/minecraft/the_nether/region");
    fs::create_dir_all(&region).unwrap();
    // 不压缩（3）的一个区块 [2, 0]，只有 1.20.1 的 `DataVersion`。
    // One uncompressed (3) chunk at [2, 0] holding just the `DataVersion` of 1.20.1.
    let nbt = [
        &[10, 0, 0, 3, 0, 11][..],
        b"DataVersion",
        &3465_i32.to_be_bytes(),
        &[0],
    ]
    .concat();
    let mut bytes = vec![0; 8192];
    bytes[8..12].copy_from_slice(&(2 << 8 | 1_i32).to_be_bytes());
    bytes.extend((nbt.len() as i32 + 1).to_be_bytes());
    bytes.push(3);
    bytes.extend(nbt);
    bytes.resize(3 * 4096, 0);
    let file = region.join("r.0.0.mca");
    fs::write(&file, &bytes).unwrap();
    let line = failure(folder.path(), &[]);
    for part in [
        "1 个区块（下界 1 个；区块坐标例如下界 [2, 0]）",
        "旧版",
        "存档没有改动",
        "--forceUpgrade",
        folder.path().join("world").to_str().unwrap(),
    ] {
        assert!(line.contains(part), "{part} / {line}");
    }
    assert_eq!(fs::read(&file).unwrap(), bytes);
    assert!(!folder.path().join("world/session.lock").exists());
    assert!(!folder.path().join("world/level.dat").exists());
}

/// 恢复不了时说人话，什么都不动。 / A restore that cannot run says why and changes nothing.
#[test]
fn a_restore_without_a_usable_backup_leaves_the_world_alone() {
    let folder = tempfile::tempdir().unwrap();
    let world = folder.path().join("world");
    fs::create_dir(&world).unwrap();
    fs::write(world.join("level.dat"), "mine").unwrap();
    fs::create_dir(folder.path().join("backups")).unwrap();
    fs::write(folder.path().join("backups/bamboo-1-a.zip"), "not a zip").unwrap();
    for name in ["bamboo-1-a.zip", "missing.zip", "../world/level.dat"] {
        let line = failure(folder.path(), &["--restore-backup", name]);
        assert!(!line.contains("Custom"), "{line}");
        assert!(!line.contains("panicked"), "{line}");
        assert_eq!(fs::read(world.join("level.dat")).unwrap(), b"mine");
        assert_eq!(fs::read_dir(&world).unwrap().count(), 1);
    }
}
