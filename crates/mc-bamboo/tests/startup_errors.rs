//! 真的启动编好的 `bamboo`：配置写坏、端口被占用时要起不来，最后一行说清怎么办。
//!
//! Starts the real `bamboo`: with a broken settings file or a port in use it must refuse to
//! start, and its last line must say what to do.

use std::{
    fs,
    io::Read,
    net::TcpListener,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

/// 启动失败时的最后一行。 / The last line of a start that failed.
fn failure(directory: &Path, address: Option<&str>) -> String {
    let mut server = Command::new(env!("CARGO_BIN_EXE_bamboo"))
        .arg("--server-dir")
        .arg(directory)
        .args(address)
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
    text.lines().last().unwrap().to_owned()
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
    let line = failure(folder.path(), None);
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

#[test]
fn a_port_in_use_says_which_and_where_to_change_it() {
    let folder = tempfile::tempdir().unwrap();
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let file = folder.path().join("server.properties");
    fs::write(&file, format!("server-ip=127.0.0.1\nserver-port={port}\n")).unwrap();
    let line = failure(folder.path(), None);
    for part in [
        format!("端口 {port} 已经被占用"),
        "Minecraft".to_owned(),
        format!("{} 里的 server-port", file.display()),
    ] {
        assert!(line.contains(&part), "{part} / {line}");
    }
    let line = failure(folder.path(), Some(&format!("127.0.0.1:{port}")));
    assert!(line.contains("命令行"), "{line}");
}
