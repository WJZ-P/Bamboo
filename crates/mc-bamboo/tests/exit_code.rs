//! 进程的退出码：存全了是 0，没起来是 1，停下了但有东西没存进盘里是 74。
//! The process exit status: 0 with everything saved, 1 when it never came up, 74 when it
//! stopped without saving everything.
#![cfg(unix)]

mod support;

use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use support::ServerProcess;

const WAIT: Duration = Duration::from_secs(120);

fn start(dir: &Path, stdout: &Path) -> ServerProcess {
    ServerProcess(
        Command::new(env!("CARGO_BIN_EXE_bamboo"))
            .args(["127.0.0.1:0", "--server-dir"])
            .arg(dir)
            .env("RUST_LOG", "info")
            .stdin(Stdio::piped())
            .stdout(fs::File::create(stdout).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    )
}

fn console(server: &mut ServerProcess, line: &str) {
    let stdin = server.stdin.as_mut().unwrap();
    stdin.write_all(format!("{line}\n").as_bytes()).unwrap();
}

fn wait_for(stdout: &Path, text: &str) {
    let deadline = Instant::now() + WAIT;
    loop {
        let output = fs::read_to_string(stdout).unwrap_or_default();
        if output.contains(text) {
            return;
        }
        assert!(Instant::now() < deadline, "no {text:?} in:\n{output}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn exit_code(mut server: ServerProcess, stdout: &Path) -> Option<i32> {
    let deadline = Instant::now() + WAIT;
    loop {
        if let Some(status) = server.try_wait().unwrap() {
            return status.code();
        }
        assert!(
            Instant::now() < deadline,
            "the server did not stop:\n{}",
            fs::read_to_string(stdout).unwrap_or_default()
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// 改过的区块最后一次存盘失败（`region/` 换成了一个普通文件）：日志列出它，退出码 74。
/// 目录恢复以后再开关一次是 0；同一个世界已经有服务端开着时，第二个起不来，是 1。
///
/// The final save of an edited chunk fails (`region/` was swapped for a plain file): the log
/// lists it and the status is 74. With the directory back, another run exits 0; a second
/// server on a world that is already open cannot start and exits 1.
#[test]
fn the_exit_status_tells_whether_everything_was_saved() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(
        dir.join("server.properties"),
        "online-mode=false\nlevel-type=minecraft:flat\nlevel-seed=0\n",
    )
    .unwrap();
    let region = dir.join("world/dimensions/minecraft/overworld/region");
    let aside = dir.join("region-aside");

    let stdout = dir.join("unsaved.txt");
    let mut server = start(dir, &stdout);
    console(&mut server, "save-off");
    console(&mut server, "forceload add 0 0");
    console(&mut server, "setblock 0 100 0 stone");
    let deadline = Instant::now() + WAIT;
    while !fs::read_to_string(&stdout)
        .unwrap_or_default()
        .contains("Changed the block")
    {
        assert!(Instant::now() < deadline, "the chunk never loaded");
        thread::sleep(Duration::from_millis(200));
        console(&mut server, "setblock 0 100 0 stone");
    }
    fs::rename(&region, &aside).unwrap();
    fs::write(&region, b"not a directory").unwrap();
    console(&mut server, "stop");
    assert_eq!(exit_code(server, &stdout), Some(74));
    let output = fs::read_to_string(&stdout).unwrap();
    assert!(
        output.contains("could not be written before shutdown"),
        "{output}"
    );
    // 大事记里也写着，提醒留到下次开起来。 / The timeline says so too, and the reminder stays until
    // the next start.
    let last_entry = || {
        let timeline = fs::read_to_string(dir.join("bamboo-timeline.jsonl")).unwrap();
        timeline.lines().last().unwrap().to_owned()
    };
    let entry = last_entry();
    assert!(
        entry.contains(r#""kind":"crashed""#) && entry.contains(r#""reason":"unsaved""#),
        "{entry}"
    );
    let marker = fs::read_to_string(dir.join("bamboo-running.json")).unwrap();
    assert!(marker.contains(r#""reason":"unsaved""#), "{marker}");

    fs::remove_file(&region).unwrap();
    fs::rename(&aside, &region).unwrap();
    let stdout = dir.join("saved.txt");
    let mut server = start(dir, &stdout);
    wait_for(&stdout, "Bamboo is listening on");
    // 主控回了一条命令，世界一定已经开好、拿着锁。
    // An answered command means the world is open and holds its lock.
    console(&mut server, "list");
    wait_for(&stdout, "players online");
    let refused = dir.join("refused.txt");
    let second = start(dir, &refused);
    assert_eq!(exit_code(second, &refused), Some(1));
    console(&mut server, "stop");
    assert_eq!(exit_code(server, &stdout), Some(0));
    assert!(last_entry().contains(r#""kind":"stopped""#));
    assert!(!dir.join("bamboo-running.json").exists());
}
