//! 谁没进来、谁掉了线、为什么，日志里要有一行 INFO；玩家看到的文字不变。
//!
//! 单独一个测试进程：日志走全局订阅者，世界线程和连接任务写的都收得到。各个测试并行跑，
//! 靠客户端自己的端口认出是哪条连接。
//!
//! Who could not join, who lost the connection and why must be one INFO line, without changing
//! what the player sees.
//!
//! A test process of its own: a global subscriber collects lines from the world thread and the
//! connection tasks alike. Tests run in parallel and tell connections apart by client port.

mod common;

use std::{
    fs, io,
    sync::{Mutex, OnceLock},
    time::Duration,
};

use common::{
    Client, LOGIN_INTENT, STATUS_INTENT, TEST_DEADLINE, TestServer, client_information,
    disconnect_body, frame, handshake, handshake_with_protocol, hello, json_packet, packet_id,
    ping_request, player::offline_uuid, status_request, translated,
};
use mc_bamboo_data::packets::{configuration, login, play};
use mc_bamboo_server::{GAME_VERSION, PROTOCOL_VERSION, ServerConfig};
use serde_json::json;
use tokio::time::{sleep, timeout};

/// 一个来源每五分钟最多记这么多行。 / Lines one source gets every five minutes.
const LINES_PER_SOURCE: usize = 20;

fn log() -> &'static Mutex<Vec<u8>> {
    static LOG: OnceLock<Mutex<Vec<u8>>> = OnceLock::new();
    LOG.get_or_init(|| {
        struct Writer;
        impl io::Write for Writer {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                LOG.wait().lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        tracing_subscriber::fmt()
            .with_max_level(tracing::Level::INFO)
            .with_ansi(false)
            .with_writer(|| Writer)
            .init();
        Mutex::default()
    })
}

/// 含有 `part` 的行，去掉时间、级别和模块。 / Lines with `part`, without time, level and module.
fn lines_with(part: &str) -> Vec<String> {
    let text = String::from_utf8(log().lock().unwrap().clone()).unwrap();
    text.lines()
        .filter(|line| line.contains(part))
        .map(|line| {
            let (_, line) = line.split_once(" INFO ").expect("只该有 INFO");
            line.split_once(": ").unwrap().1.to_owned()
        })
        .collect()
}

/// 等 `part` 出现够 `count` 行。 / Wait until `count` lines hold `part`.
async fn wait_for(part: &str, count: usize) -> Vec<String> {
    timeout(TEST_DEADLINE, async {
        loop {
            let lines = lines_with(part);
            if lines.len() >= count {
                return lines;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("没等到 {count} 行 {part}：{:?}", lines_with(part)))
}

fn address(client: &Client) -> String {
    format!("/{}", client.stream.local_addr().unwrap())
}

fn small_world() -> ServerConfig {
    log();
    ServerConfig {
        view_distance: 2,
        ..ServerConfig::default()
    }
}

/// 放着这几份名单的服务器目录。 / A server folder holding these lists.
fn lists(files: &[(&str, String)]) -> (tempfile::TempDir, ServerConfig) {
    let folder = tempfile::tempdir().unwrap();
    for (name, text) in files {
        fs::write(folder.path().join(name), text).unwrap();
    }
    let config = ServerConfig {
        list_directory: folder.path().to_owned(),
        ..small_world()
    };
    (folder, config)
}

const BAN: &str = r#""created":"2026-09-15 11:20:48 +0000","source":"Server","expires":"forever","reason":"testing""#;

/// 发完 `packets` 之后要在登录阶段收到 `reason`，日志里要有 `Disconnecting 谁: line`。
///
/// After `packets` the login phase must answer with `reason`, and the log must say
/// `Disconnecting who: line`.
async fn refused(
    server: &TestServer,
    packets: &[Vec<u8>],
    name: Option<&str>,
    reason: serde_json::Value,
    line: &str,
) {
    let mut client = server.connect().await;
    let address = address(&client);
    for packet in packets {
        client.send(packet).await;
    }
    let (id, sent) = json_packet(&client.read_frame().await);
    assert_eq!(id, login::clientbound::LOGIN_DISCONNECT);
    assert_eq!(sent, reason);
    client.assert_closed().await;
    drop(client);
    let who = name.map_or_else(|| address.clone(), |name| format!("{name} ({address})"));
    assert_eq!(
        wait_for(&address, 1).await,
        [format!("Disconnecting {who}: {line}")]
    );
    // 之后客户端断开不再多记一行。 / The client closing afterwards adds no second line.
    sleep(Duration::from_millis(100)).await;
    assert_eq!(lines_with(&address).len(), 1);
}

#[tokio::test]
async fn every_refusal_before_joining_is_logged_with_its_reason() {
    let server = TestServer::start(small_world()).await;
    for (protocol, key) in [
        (753, "multiplayer.disconnect.outdated_client"),
        (776, "multiplayer.disconnect.incompatible"),
    ] {
        refused(
            &server,
            &[handshake_with_protocol(protocol, LOGIN_INTENT)],
            None,
            json!({ "translate": key, "with": [GAME_VERSION] }),
            &format!(
                "Incompatible client! Please use {GAME_VERSION} (client protocol {protocol}, server {GAME_VERSION} protocol {PROTOCOL_VERSION})"
            ),
        )
        .await;
    }
    refused(
        &server,
        &[handshake(3)],
        None,
        json!({ "translate": "multiplayer.disconnect.transfers_disabled" }),
        "This server does not accept transfers",
    )
    .await;
    let exception = "java.lang.IllegalStateException: Invalid characters in username";
    refused(
        &server,
        &[handshake(LOGIN_INTENT), hello("a\nINFO b")],
        Some("a\\nINFO b"),
        json!({
            "translate": "disconnect.genericReason",
            "with": [format!("Internal Exception: {exception}")],
        }),
        &format!("Internal Exception: {exception}"),
    )
    .await;
    refused(
        &server,
        &[
            handshake(LOGIN_INTENT),
            frame(&[login::serverbound::COOKIE_RESPONSE as u8, 1, b'k', 0]),
        ],
        None,
        json!({ "translate": "multiplayer.disconnect.unexpected_query_response" }),
        "Unexpected custom data from client",
    )
    .await;
}

#[tokio::test]
async fn the_lists_and_a_full_server_say_who_was_refused() {
    let banned = offline_uuid("Banned");
    let (_folder, config) = lists(&[(
        "banned-players.json",
        format!(r#"[{{"uuid":"{banned}","name":"Banned",{BAN}}}]"#),
    )]);
    let server = TestServer::start(ServerConfig {
        white_list: true,
        ..config
    })
    .await;
    let login = |name| [handshake(LOGIN_INTENT), hello(name)];
    refused(
        &server,
        &login("Banned"),
        Some("Banned"),
        json!({
            "translate": "multiplayer.disconnect.banned.reason",
            "with": [{ "text": "testing" }],
        }),
        "You are banned from this server. Reason: testing",
    )
    .await;
    refused(
        &server,
        &login("Stranger"),
        Some("Stranger"),
        json!({ "translate": "multiplayer.disconnect.not_whitelisted", "with": [] }),
        "You are not white-listed on this server!",
    )
    .await;

    let (_folder, config) = lists(&[(
        "banned-ips.json",
        format!(r#"[{{"ip":"127.0.0.1",{BAN}}}]"#),
    )]);
    let server = TestServer::start(config).await;
    refused(
        &server,
        &login("Kitten"),
        Some("Kitten"),
        json!({
            "translate": "multiplayer.disconnect.banned_ip.reason",
            "with": [{ "text": "testing" }],
        }),
        "Your IP address is banned from this server. Reason: testing",
    )
    .await;

    let server = TestServer::start(ServerConfig {
        max_players: 0,
        ..small_world()
    })
    .await;
    refused(
        &server,
        &login("Late"),
        Some("Late"),
        json!({ "translate": "multiplayer.disconnect.server_full" }),
        "The server is full!",
    )
    .await;
}

#[tokio::test]
async fn slow_logins_and_lost_connections_are_logged() {
    let server = TestServer::start(ServerConfig {
        pre_play_timeout: Duration::from_millis(400),
        ..small_world()
    })
    .await;
    refused(
        &server,
        &[handshake(LOGIN_INTENT)],
        None,
        json!({ "translate": "multiplayer.disconnect.slow_login" }),
        "Took too long to log in",
    )
    .await;

    // 配置阶段到点。 / The limit expires during configuration.
    let mut client = server.connect().await;
    let slow = address(&client);
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Slow")).await;
    client.read_until(login::clientbound::LOGIN_FINISHED).await;
    client
        .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
        .await;
    let lines = wait_for(&slow, 1).await;
    assert!(
        lines[0].starts_with(&format!(
            "Slow ({slow}) lost connection: did not finish joining within"
        )),
        "{lines:?}"
    );

    // 登录到一半自己走了，和解不开的包。 / Leaving halfway through login, and a broken packet.
    let mut client = server.connect().await;
    let gone = address(&client);
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Gone")).await;
    client.read_until(login::clientbound::LOGIN_FINISHED).await;
    drop(client);
    let lines = wait_for(&gone, 1).await;
    assert!(
        lines[0].starts_with(&format!("Gone ({gone}) lost connection: Disconnected")),
        "{lines:?}"
    );
    let mut client = server.connect().await;
    let broken = address(&client);
    client.send(&frame(b"ET / HTTP/1.1")).await;
    client.assert_closed().await;
    let lines = wait_for(&broken, 1).await;
    assert!(
        lines[0].starts_with(&format!("{broken} lost connection: ")),
        "{lines:?}"
    );
    // 没进过游戏的不算加入也不算离开。 / Nobody here ever joined or left the game.
    for name in ["Slow", "Gone"] {
        assert_eq!(lines_with(&format!("{name} joined")), [""; 0]);
        assert_eq!(lines_with(&format!("{name} left")), [""; 0]);
    }
}

#[tokio::test]
async fn pings_and_port_probes_are_not_logged() {
    let server = TestServer::start(small_world()).await;
    let mut ping = server.connect().await;
    let mut quiet = vec![address(&ping)];
    ping.send(&handshake(STATUS_INTENT)).await;
    ping.send(&status_request()).await;
    ping.read_frame().await;
    ping.send(&ping_request(1)).await;
    ping.read_frame().await;
    // 列表里只看一眼就关。 / A list that closes after a look.
    let mut look = server.connect().await;
    quiet.push(address(&look));
    look.send(&handshake(STATUS_INTENT)).await;
    look.send(&status_request()).await;
    look.read_frame().await;
    // 旧式 ping，和连上就关的端口探测。 / The legacy ping, and a probe that just connects.
    let mut legacy = server.connect().await;
    quiet.push(address(&legacy));
    legacy.send(&[0xFE, 0x01, 0xFA]).await;
    let probe = server.connect().await;
    quiet.push(address(&probe));
    drop((ping, look, legacy, probe));

    sleep(Duration::from_millis(500)).await;
    for address in quiet {
        assert_eq!(lines_with(&address), [""; 0]);
    }
}

#[tokio::test]
async fn joining_and_leaving_read_like_vanilla() {
    let mut server = TestServer::start(small_world()).await;
    let story = |name: &'static str, address: String, reason: &'static str| async move {
        wait_for(&format!("{name} left the game"), 1).await;
        let mut lines = lines_with(name);
        lines.retain(|line| line.starts_with(name));
        assert_eq!(lines.len(), 4, "{lines:?}");
        let id = lines[0]
            .strip_prefix(&format!("{name}[{address}] logged in with entity id "))
            .and_then(|rest| rest.split_once(" at ("))
            .unwrap_or_else(|| panic!("{lines:?}"));
        assert!(
            id.0.parse::<i32>().is_ok() && id.1.contains(".5, "),
            "{lines:?}"
        );
        assert_eq!(lines[1], format!("{name} joined the game"));
        assert_eq!(lines[2], format!("{name} lost connection: {reason}"));
        assert_eq!(lines[3], format!("{name} left the game"));
    };

    let mut client = server.join("Leaver").await;
    let from = address(&client);
    client.read_until(play::clientbound::LOGIN).await;
    drop(client);
    wait_for("Leaver left the game", 1).await;
    let lines = lines_with("Leaver lost connection");
    assert!(
        lines[0].starts_with("Leaver lost connection: Disconnected"),
        "{lines:?}"
    );
    assert!(lines_with(&from)[0].starts_with(&format!("Leaver[{from}] logged in")));

    let impatient = TestServer::start(ServerConfig {
        keep_alive_interval: Duration::from_millis(300),
        ..small_world()
    })
    .await;
    let mut client = impatient.join("Silent").await;
    let from = address(&client);
    let bye = client.read_until(play::clientbound::DISCONNECT).await;
    assert_eq!(disconnect_body(&bye), translated("disconnect.timeout"));
    story("Silent", from, "Timed out").await;

    let mut client = server.join("Rude").await;
    let from = address(&client);
    client.read_until(play::clientbound::LOGIN).await;
    assert!(server.handle.console_command("kick Rude go away"));
    client.read_until(play::clientbound::DISCONNECT).await;
    story("Rude", from, "go away").await;

    let mut client = server.join("Stayer").await;
    let from = address(&client);
    client.read_until(play::clientbound::LOGIN).await;
    server.shutdown().await;
    story("Stayer", from, "Server closed").await;
}

#[tokio::test]
async fn a_second_login_says_why_the_first_one_ended() {
    let server = TestServer::start(small_world()).await;
    let mut first = server.join("Twice").await;
    first.read_until(play::clientbound::LOGIN).await;
    let mut second = server.join("Twice").await;
    second.read_until(play::clientbound::LOGIN).await;
    let lines = wait_for("Twice lost connection", 1).await;
    assert_eq!(
        lines[0],
        "Twice lost connection: You logged in from another location"
    );
}

#[tokio::test]
async fn hidden_addresses_stay_out_of_every_line() {
    let server = TestServer::start(ServerConfig {
        log_ips: false,
        white_list: true,
        ..small_world()
    })
    .await;
    let mut client = server.connect().await;
    let address = address(&client);
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Shy")).await;
    client.read_frame().await;
    assert_eq!(
        wait_for("Shy", 1).await,
        ["Disconnecting Shy (IP hidden): You are not white-listed on this server!"]
    );
    assert_eq!(lines_with(&address), [""; 0]);
}

/// 扫描器连得再多，日志也只多有限的几行；最后一行说明后面不记了。
///
/// However often a scanner connects, the log grows by a bounded number of lines, the last of
/// which says that more are hidden.
#[tokio::test]
async fn a_flood_from_one_address_does_not_fill_the_log() {
    let server = TestServer::start(small_world()).await;
    let mut addresses = Vec::new();
    for _ in 0..LINES_PER_SOURCE * 2 {
        let mut client = server.connect().await;
        addresses.push(address(&client));
        client.send(&handshake_with_protocol(1, LOGIN_INTENT)).await;
        let (id, _) = json_packet(&client.read_frame().await);
        assert_eq!(id, login::clientbound::LOGIN_DISCONNECT);
    }
    sleep(Duration::from_millis(200)).await;
    let lines: Vec<String> = addresses
        .iter()
        .flat_map(|address| lines_with(address))
        .collect();
    assert_eq!(lines.len(), LINES_PER_SOURCE, "{lines:?}");
    assert!(lines.last().unwrap().contains("not logged"), "{lines:?}");
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.contains("not logged"))
            .count(),
        1
    );
}

#[tokio::test]
async fn running_out_of_slots_is_logged() {
    let server = TestServer::start(ServerConfig {
        max_pre_play_connections: 1,
        ..small_world()
    })
    .await;
    let waiting = server.connect().await;
    sleep(Duration::from_millis(100)).await;
    let mut client = server.connect().await;
    let address = address(&client);
    client.assert_closed().await;
    let lines = wait_for(&address, 1).await;
    assert!(
        lines[0].contains("lost connection: too many connections")
            && lines[0].contains("max_pre_play_connections"),
        "{lines:?}"
    );
    drop(waiting);
}

/// 配置阶段被踢（没请求过的回应）也要有原因。
///
/// A disconnect during configuration (an answer nobody asked for) has a reason too.
#[tokio::test]
async fn a_configuration_disconnect_is_logged() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.connect().await;
    let address = address(&client);
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Odd")).await;
    client.read_until(login::clientbound::LOGIN_FINISHED).await;
    client
        .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
        .await;
    client.send(&client_information(2)).await;
    client
        .send(&frame(&[
            configuration::serverbound::COOKIE_RESPONSE as u8,
            1,
            b'k',
            0,
        ]))
        .await;
    let bye = client
        .read_until(configuration::clientbound::DISCONNECT)
        .await;
    assert_eq!(packet_id(&bye), configuration::clientbound::DISCONNECT);
    assert_eq!(
        wait_for(&address, 1).await,
        [format!(
            "Odd ({address}) lost connection: Unexpected custom data from client"
        )]
    );
}
