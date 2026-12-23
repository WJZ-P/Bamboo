//! 命令行版的大事记：控制台和信号停的分得清，被杀掉的下次开服时补记。
//! The CLI's timeline: a console stop and a signal are told apart, and a killed run is recorded by
//! the next start.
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

use serde_json::{Value, json};
use support::ServerProcess;

const WAIT: Duration = Duration::from_secs(120);
const TIMELINE: &str = "bamboo-timeline.jsonl";
const RUNNING: &str = "bamboo-running.json";

fn bamboo(dir: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_bamboo"));
    command.arg("--server-dir").arg(dir);
    command.stdout(Stdio::null()).stderr(Stdio::null());
    command
}

fn start(dir: &Path) -> ServerProcess {
    let mut command = bamboo(dir);
    command.arg("127.0.0.1:0").stdin(Stdio::piped());
    ServerProcess(command.spawn().unwrap())
}

fn events(dir: &Path) -> Vec<Value> {
    let text = fs::read_to_string(dir.join(TIMELINE)).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// 等到文件里有 `count` 条，返回最后一条。 / Wait for that many entries and return the last.
fn wait_for(dir: &Path, count: usize) -> Value {
    let deadline = Instant::now() + WAIT;
    loop {
        let mut events = events(dir);
        if events.len() >= count {
            return events.swap_remove(count - 1);
        }
        assert!(Instant::now() < deadline, "only {events:#?}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn finish(mut server: ServerProcess) {
    let deadline = Instant::now() + WAIT;
    while server.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline, "the server did not stop");
        thread::sleep(Duration::from_millis(50));
    }
}

fn signal(server: &ServerProcess, name: &str) {
    let pid = server.id().to_string();
    let sent = Command::new("kill").args([name, &pid]).status().unwrap();
    assert!(sent.success());
}

#[test]
fn a_killed_run_is_recorded_by_the_next_one() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    fs::write(
        dir.join("server.properties"),
        "online-mode=false\nlevel-type=minecraft:flat\nlevel-seed=0\n",
    )
    .unwrap();

    let mut server = start(dir);
    assert_eq!(wait_for(dir, 1)["kind"], "started");
    let running: Value = serde_json::from_slice(&fs::read(dir.join(RUNNING)).unwrap()).unwrap();
    assert_eq!(running["pid"], server.id());
    let stdin = server.stdin.as_mut().unwrap();
    stdin.write_all(b"stop\n").unwrap();
    finish(server);
    let stopped = wait_for(dir, 2);
    assert_eq!(
        (&stopped["kind"], &stopped["by"]["kind"]),
        (&"stopped".into(), &"console".into())
    );
    assert!(!dir.join(RUNNING).exists());

    let server = start(dir);
    wait_for(dir, 3);
    signal(&server, "-KILL");
    finish(server);
    assert!(dir.join(RUNNING).exists(), "来不及删");

    // 离线备份也写进同一份，顺便认出上一次没停好。
    // An offline backup writes the same timeline and notices the unclean stop on the way.
    assert!(bamboo(dir).arg("--backup").status().unwrap().success());
    let events = events(dir);
    let [.., started, crashed, backup] = &events[..] else {
        panic!("{events:#?}")
    };
    assert_eq!(
        (&crashed["kind"], &crashed["reason"]),
        (&"crashed".into(), &"killed".into())
    );
    assert_eq!(
        (&crashed["online"], &crashed["report"]),
        (&json!([]), &Value::Null)
    );
    assert_eq!(crashed["atMs"], crashed["lastAliveMs"]);
    assert!(crashed["atMs"].as_u64() >= started["atMs"].as_u64());
    assert_eq!(
        (&backup["kind"], &backup["ok"]),
        (&"backup".into(), &true.into())
    );

    let server = start(dir);
    assert_eq!(wait_for(dir, 6)["kind"], "started", "只补记一次");
    signal(&server, "-TERM");
    finish(server);
    assert_eq!(wait_for(dir, 7)["by"], json!({ "kind": "system" }));
    let ids = self::events(dir)
        .into_iter()
        .map(|event| event["id"].as_u64().unwrap());
    assert!(ids.eq(1..=7), "编号接着走");
    assert!(!dir.join(RUNNING).exists());
}
