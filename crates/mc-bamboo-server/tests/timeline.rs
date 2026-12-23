//! 大事记：谁开的、谁停的、谁来谁走、谁没进来，走真的连接和世界记下来。
//!
//! The timeline as real connections and a real world write it: who started and stopped the
//! server, who came and went, and who did not get in.

mod common;

use std::{fs, path::Path, time::Duration};

use common::{
    LOGIN_INTENT, TEST_DEADLINE, TestServer, client_information, frame, handshake,
    handshake_with_protocol, hello, packet_id,
    player::{Answers, Player, offline_uuid},
    wire::{Login, chat_command},
};
use mc_bamboo_data::packets::{login, play};
use mc_bamboo_server::{
    ServerConfig, ServerEvent, config_files,
    timeline::{Timeline, Who},
};
use serde_json::{Value, json};
use tokio::time::{sleep, timeout};

/// 一个真的服务器目录：平坦世界，有存档。 / A real server directory with a saved flat world.
struct Home(tempfile::TempDir);

impl Home {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        fs::write(
            home.path().join("server.properties"),
            "online-mode=false\nlevel-type=minecraft:flat\nview-distance=2\nsimulation-distance=2\n",
        )
        .unwrap();
        Self(home)
    }

    fn path(&self) -> &Path {
        self.0.path()
    }

    fn config(&self) -> ServerConfig {
        let files = config_files::read(self.path()).unwrap();
        files.to_server_config(self.path())
    }
}

/// 进了世界的玩家，不等区块。 / A player in the world, without waiting for chunks.
async fn visit(server: &TestServer, name: &str) -> Player {
    let mut player = server.spawn_player(name, 2, Answers::default()).await;
    player.expect::<Login>(|_| true).await;
    player
}

/// 从头到现在记下的事，早的在前。 / Everything recorded so far, earliest first.
fn seen(home: &Home) -> Vec<Value> {
    let page = Timeline::open(home.path()).page(None, 200, None);
    let events = page.events.into_iter().rev();
    events.map(|entry| Value::clone(&entry)).collect()
}

/// 等到最后一件是 `kind`，返回它。 / Wait until the last entry is of this kind and return it.
async fn last(home: &Home, kind: &str) -> Value {
    timeout(TEST_DEADLINE, async {
        loop {
            if let Some(last) = seen(home).pop()
                && last["kind"] == kind
            {
                return last;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("没有等到 {kind}：{:#?}", seen(home)))
}

fn kinds(home: &Home) -> Vec<String> {
    let seen = seen(home).into_iter();
    seen.map(|entry| entry["kind"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn visits_are_recorded_with_why_they_ended() {
    let home = Home::new();
    let mut server = TestServer::start(ServerConfig {
        keep_alive_interval: Duration::from_secs(1),
        ..home.config()
    })
    .await;
    let started = last(&home, "started").await;
    assert_eq!(started["by"], json!({ "kind": "console" }));
    assert!(started["tookMs"].as_u64().unwrap() > 0);

    // 自己走的。 / Leaving by choice.
    let mut client = server.join("Steve").await;
    client.read_until(play::clientbound::LOGIN).await;
    let joined = last(&home, "joined").await;
    let uuid = offline_uuid("Steve").to_string();
    assert_eq!(
        (&joined["name"], &joined["uuid"]),
        (&"Steve".into(), &uuid.into())
    );
    assert_eq!(joined["first"], true);
    drop(client);
    let left = last(&home, "left").await;
    assert_eq!(
        (&left["reason"], &left["detail"]),
        (&"quit".into(), &Value::Null)
    );

    // 被踢，带上给他看的话。再来就不是头一回了。 / Kicked, with what they were shown.
    let player = visit(&server, "Steve").await;
    assert_eq!(last(&home, "joined").await["first"], false);
    assert!(server.handle.console_command("kick Steve go away"));
    player.wait_closed().await;
    let left = last(&home, "left").await;
    assert_eq!(
        (&left["reason"], &left["detail"]),
        (&"kicked".into(), &"go away".into())
    );

    // 断了网：不再回心跳。 / The network is gone: no more keep-alive answers.
    let player = visit(&server, "Steve").await;
    player.stop_answering_keep_alives();
    player.wait_closed().await;
    let left = last(&home, "left").await;
    assert_eq!(
        (&left["reason"], &left["detail"]),
        (&"timeout".into(), &Value::Null)
    );
    assert!(left["stayedMs"].as_u64().unwrap() >= 1_000, "{left}");

    // 同一个账号又登录一次。 / The same account logs in again.
    let first = visit(&server, "Twice").await;
    let second = visit(&server, "Twice").await;
    first.wait_closed().await;
    timeout(TEST_DEADLINE, async {
        while kinds(&home).iter().filter(|kind| *kind == "joined").count() < 5 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let story = seen(&home);
    let [.., left, back] = &story[..] else {
        panic!("{story:#?}")
    };
    assert_eq!(
        (&left["kind"], &back["kind"]),
        (&"left".into(), &"joined".into())
    );
    assert_eq!(left["detail"], "You logged in from another location");

    // 关服时还在的人是因为关服走的。 / Whoever is still here leaves because of the stop.
    server.handle.stopped_by(Who::Panel);
    server.shutdown_within(Duration::from_secs(60)).await;
    drop(second);
    let story = seen(&home);
    let [.., left, stopped] = &story[..] else {
        panic!("{story:#?}")
    };
    assert_eq!(
        (&left["name"], &left["reason"]),
        (&"Twice".into(), &"shutdown".into())
    );
    assert_eq!(stopped["kind"], "stopped");
    assert_eq!(stopped["by"], json!({ "kind": "panel" }));
    assert!(stopped["ranMs"].as_u64().unwrap() > 1_000);
}

/// 谁停的：游戏里的管理员、控制台、系统信号。 / Who stopped it: an operator, the console, a signal.
#[tokio::test]
async fn a_stop_names_who_asked_for_it() {
    let home = Home::new();
    let admin = offline_uuid("Admin");
    fs::write(
        home.path().join("ops.json"),
        format!(r#"[{{"uuid":"{admin}","name":"Admin","level":4}}]"#),
    )
    .unwrap();
    let mut server = TestServer::start(home.config()).await;
    let player = visit(&server, "Admin").await;
    player.send(&chat_command("stop")).await;
    player.wait_closed().await;
    server.shutdown_within(Duration::from_secs(60)).await;
    let stopped = last(&home, "stopped").await;
    assert_eq!(
        stopped["by"],
        json!({ "kind": "player", "uuid": admin.to_string(), "name": "Admin" })
    );

    let mut server = TestServer::start(home.config()).await;
    last(&home, "started").await;
    assert!(server.handle.console_command("stop"));
    last(&home, "stopped").await;
    server.shutdown_within(Duration::from_secs(60)).await;
    assert_eq!(
        seen(&home).pop().unwrap()["by"],
        json!({ "kind": "console" })
    );

    let mut server = TestServer::start(home.config()).await;
    server.shutdown_within(Duration::from_secs(60)).await;
    let story = seen(&home);
    let [.., started, stopped] = &story[..] else {
        panic!("{story:#?}")
    };
    assert_eq!(started["kind"], "started", "刚打开就停，开服那条也在");
    assert_eq!(stopped["by"], json!({ "kind": "system" }));
    assert!(!home.path().join("bamboo-running.json").exists());
}

#[tokio::test]
async fn whoever_does_not_get_in_is_recorded_with_the_reason() {
    let home = Home::new();
    let banned = offline_uuid("Banned");
    fs::write(
        home.path().join("banned-players.json"),
        format!(
            r#"[{{"uuid":"{banned}","name":"Banned","created":"2026-09-15 11:20:48 +0000","source":"Server","expires":"forever","reason":"griefing"}}]"#
        ),
    )
    .unwrap();
    let server = TestServer::start(ServerConfig {
        white_list: true,
        ..home.config()
    })
    .await;
    last(&home, "started").await;
    let refuse = async |packets: &[Vec<u8>]| {
        let mut client = server.connect().await;
        for packet in packets {
            client.send(packet).await;
        }
        let answer = client.read_frame().await;
        assert_eq!(packet_id(&answer), login::clientbound::LOGIN_DISCONNECT);
        client.assert_closed().await;
    };
    let hello_as = |name| [handshake(LOGIN_INTENT), hello(name)];

    refuse(&hello_as("Banned")).await;
    let entry = last(&home, "refused").await;
    assert_eq!(
        (&entry["reason"], &entry["detail"]),
        (&"banned".into(), &"griefing".into())
    );
    assert_eq!(entry["uuid"], banned.to_string());
    assert_eq!(entry["name"], "Banned");

    // 版本不对时还没报名字；反复试只有一条。 / A wrong version comes before the name, and trying
    // again and again stays one entry.
    for _ in 0..5 {
        refuse(&[handshake_with_protocol(767, LOGIN_INTENT)]).await;
    }
    let entry = last(&home, "refused").await;
    assert_eq!(
        (&entry["reason"], &entry["detail"]),
        (&"version".into(), &"767".into())
    );
    assert_eq!(entry["name"], Value::Null);
    assert_eq!(seen(&home).len(), 3, "{:#?}", seen(&home));

    refuse(&hello_as("Stranger")).await;
    let entry = last(&home, "refused").await;
    assert_eq!(
        (&entry["name"], &entry["reason"]),
        (&"Stranger".into(), &"whitelist".into())
    );

    // 扫端口的、只看一眼服务器列表的不记。 / Port scanners leave no entry.
    let mut scanner = server.connect().await;
    scanner.send(&frame(b"GET / HTTP/1.1")).await;
    scanner.assert_closed().await;
    sleep(Duration::from_millis(100)).await;
    assert_eq!(seen(&home).len(), 4);
}

/// 登录了、还没进世界就断开的，不算来过：没有「进来」和「离开」，只记没进来。
///
/// Someone who logs in and is gone before the world never came: no join and no leave, only an
/// entry that they did not get in.
#[tokio::test]
async fn loading_does_not_count_as_being_here() {
    let home = Home::new();
    let server = TestServer::start(home.config()).await;
    last(&home, "started").await;
    let mut events = server.handle.subscribe();
    let mut client = server.connect().await;
    client
        .configure_with(&client_information(2), "Loading")
        .await;
    sleep(Duration::from_millis(100)).await;
    assert!(events.try_recv().is_err(), "还在读条");
    assert_eq!(kinds(&home), ["started"]);
    drop(client);
    let entry = last(&home, "refused").await;
    assert_eq!(
        (&entry["name"], &entry["reason"]),
        (&"Loading".into(), &"other".into())
    );
    assert_eq!(entry["detail"], Value::Null);
    let event = timeout(TEST_DEADLINE, events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event, ServerEvent::LoginEnded(player) if player.name == "Loading"));

    let mut client = server.join("Loading").await;
    client.read_until(play::clientbound::LOGIN).await;
    let event = timeout(TEST_DEADLINE, events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event, ServerEvent::PlayerJoined(_)));
    drop(client);
    let event = timeout(TEST_DEADLINE, events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(event, ServerEvent::PlayerLeft(_)));
    last(&home, "left").await;
}

/// 没有正版账号的朋友连正版服：客户端在自己那边就拦下了，服务端只看到他断开，也要说得出是验证
/// 没过。
///
/// A friend without an account on an online-mode server: their own client gives up and the server
/// only sees them leave. That still counts as failing authentication.
#[tokio::test]
async fn leaving_when_asked_for_an_account_is_an_authentication_failure() {
    let home = Home::new();
    let server = TestServer::start(ServerConfig {
        online_mode: true,
        session_server_url: "http://127.0.0.1:9".into(),
        ..home.config()
    })
    .await;
    last(&home, "started").await;
    let mut client = server.connect().await;
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Cracked")).await;
    let asked = client.read_frame().await;
    assert_eq!(packet_id(&asked), login::clientbound::HELLO);
    drop(client);
    let entry = last(&home, "refused").await;
    assert_eq!(
        (&entry["name"], &entry["reason"]),
        (&"Cracked".into(), &"auth".into())
    );
    assert_eq!(
        (&entry["uuid"], &entry["detail"]),
        (&Value::Null, &Value::Null)
    );
}

/// 嵌入用法没有服务器目录，不在当前目录里留下任何文件。
/// Embedded use has no server directory and leaves no files in the current one.
#[tokio::test]
async fn an_embedded_server_keeps_no_records() {
    let mut server = TestServer::start(ServerConfig {
        view_distance: 2,
        ..ServerConfig::default()
    })
    .await;
    let mut client = server.join("Steve").await;
    client.read_until(play::clientbound::LOGIN).await;
    drop(client);
    server.shutdown().await;
    for name in [
        "bamboo.lock",
        "bamboo-timeline.jsonl",
        "bamboo-running.json",
    ] {
        assert!(!Path::new(name).exists(), "{name}");
    }
}
