//! 完整的进服流程，以及它的各种异常分支。

mod common;

use std::time::Duration;

use common::{
    LOGIN_INTENT, STATUS_INTENT, TEST_DEADLINE, TestServer, disconnect_body, frame, handshake,
    handshake_with_protocol, hello, json_packet, packet_id, status_request, translated,
};
use mc_bamboo_data::packets::{configuration, login, play};
use mc_bamboo_protocol::codec::{Reader, write_varint};
use mc_bamboo_server::{PlayerInfo, ServerConfig, ServerEvent};
use tokio::time::{sleep, timeout};
use uuid::Uuid;

/// 配置写 1 会被修正成官方的下限 2，所以实际是 `T(2)` 的 49 个区块，测试跑得快。
const VIEW_DISTANCE: u8 = 1;
const CHUNKS: usize = 49;

fn small_world() -> ServerConfig {
    ServerConfig {
        view_distance: VIEW_DISTANCE,
        ..ServerConfig::default()
    }
}

/// 等服务端处理完断开，玩家表的更新发生在连接任务结束时。
async fn wait_until_empty(server: &TestServer) {
    timeout(TEST_DEADLINE, async {
        while !server.handle.online_players().is_empty() {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("player stayed in the player list");
}

#[tokio::test]
async fn login_reports_the_configured_simulation_distance_independently() {
    for (simulation_distance, port) in [(3, 34287), (10, 34288)] {
        let mut config = small_world();
        config.properties.simulation_distance = simulation_distance;
        let server = TestServer::start_on_port(Some(0), config, port).await;
        let mut client = server.join("Kitten").await;
        let packet = client.read_frame().await;
        let mut body = Reader::new(&packet);
        assert_eq!(body.varint(), Ok(play::clientbound::LOGIN));
        body.i32().unwrap();
        body.bool().unwrap();
        for _ in 0..body.varint().unwrap() {
            body.string(32767).unwrap();
        }
        body.varint().unwrap();
        assert_eq!(body.varint(), Ok(2));
        assert_eq!(body.varint(), Ok(simulation_distance));
    }
}

#[tokio::test]
async fn player_joins_and_receives_the_world() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.join("Kitten").await;

    let login_packet = client.read_frame().await;
    assert_eq!(packet_id(&login_packet), play::clientbound::LOGIN);

    assert_eq!(client.read_chunks(CHUNKS).await, CHUNKS);
    let players = server.handle.online_players();
    assert_eq!(players.len(), 1);
    assert_eq!(players[0].name, "Kitten");
}

/// 默认配置和官方一样：登录时收到阈值 256，之后两个方向都是压缩帧。
#[tokio::test]
async fn the_server_turns_compression_on_by_default() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.join("Kitten").await;

    assert_eq!(client.compression_threshold(), Some(256));
    // 登录之后的大包都走压缩，假客户端解不开就会在这里失败。
    assert_eq!(
        packet_id(&client.read_frame().await),
        play::clientbound::LOGIN
    );
    assert_eq!(client.read_chunks(CHUNKS).await, CHUNKS);
}

/// 负的阈值关掉压缩，客户端照常能进服。
#[tokio::test]
async fn players_can_still_join_with_compression_off() {
    let config = ServerConfig {
        compression_threshold: -1,
        ..small_world()
    };
    let server = TestServer::start(config).await;
    let mut client = server.join("Kitten").await;

    assert_eq!(client.compression_threshold(), None);
    assert_eq!(
        packet_id(&client.read_frame().await),
        play::clientbound::LOGIN
    );
    assert_eq!(client.read_chunks(CHUNKS).await, CHUNKS);
}

#[tokio::test]
async fn join_order_matches_the_official_server() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.join("Kitten").await;

    let mut ids = Vec::new();
    loop {
        let id = packet_id(&client.read_frame().await);
        ids.push(id);
        if id == play::clientbound::SET_CHUNK_CACHE_CENTER {
            break;
        }
    }

    assert_eq!(
        ids,
        [
            play::clientbound::LOGIN,
            play::clientbound::CHANGE_DIFFICULTY,
            play::clientbound::PLAYER_ABILITIES,
            // `placeNewPlayer` 在能力包之后发手持槽位。 / The held slot follows the abilities.
            play::clientbound::SET_HELD_SLOT,
            play::clientbound::UPDATE_RECIPES,
            play::clientbound::ENTITY_EVENT,
            play::clientbound::COMMANDS,
            play::clientbound::RECIPE_BOOK_SETTINGS,
            play::clientbound::RECIPE_BOOK_ADD,
            play::clientbound::PLAYER_POSITION,
            play::clientbound::SERVER_DATA,
            play::clientbound::PLAYER_INFO_UPDATE,
            play::clientbound::SET_ENTITY_DATA,
            play::clientbound::UPDATE_ATTRIBUTES,
            play::clientbound::INITIALIZE_BORDER,
            play::clientbound::SET_TIME,
            play::clientbound::SET_DEFAULT_SPAWN_POSITION,
            play::clientbound::GAME_EVENT,
            play::clientbound::TICKING_STATE,
            play::clientbound::TICKING_STEP,
            play::clientbound::POST_EFFECTS,
            // 进服末尾发整个物品栏（容器 0）。 / The join ends with the whole inventory menu.
            play::clientbound::CONTAINER_SET_CONTENT,
            play::clientbound::SET_CHUNK_CACHE_CENTER,
        ]
    );
}

#[tokio::test]
async fn events_report_players_coming_and_going() {
    let server = TestServer::start(small_world()).await;
    let mut events = server.handle.subscribe();

    let client = server.join("Kitten").await;
    let joined = timeout(TEST_DEADLINE, events.recv())
        .await
        .unwrap()
        .unwrap();
    let ServerEvent::PlayerJoined(PlayerInfo { name, .. }) = joined else {
        panic!("expected a join event, got {joined:?}");
    };
    assert_eq!(name, "Kitten");

    drop(client);
    let left = timeout(TEST_DEADLINE, events.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(left, ServerEvent::PlayerLeft(_)));
}

#[tokio::test]
async fn status_follows_the_online_count() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.join("Kitten").await;
    client.read_until(play::clientbound::LOGIN).await;

    let online = async || {
        let mut pinger = server.connect().await;
        let mut opening = handshake(STATUS_INTENT);
        opening.extend(status_request());
        pinger.send(&opening).await;
        let (_, status) = json_packet(&pinger.read_frame().await);
        status["players"]["online"].as_i64().unwrap()
    };

    assert_eq!(online().await, 1);
    drop(client);
    wait_until_empty(&server).await;
    assert_eq!(online().await, 0);
}

#[tokio::test]
async fn configuration_waits_for_the_pack_and_only_disconnects_on_required_decline() {
    use configuration::{clientbound as cb, serverbound as sb};
    let pack = mc_bamboo_server::ResourcePackInfo {
        id: Uuid::from_u128(9),
        url: "https://example.org/pack".to_owned(),
        hash: "a".repeat(40),
        required: true,
        prompt: None,
    };
    let server = TestServer::start(ServerConfig {
        resource_pack: Some(pack.clone()),
        bug_report_link: Some("https://bugs.example.org".into()),
        ..small_world()
    })
    .await;
    for (name, terminal) in [("Decline", 1), ("FailedDownload", 2), ("Loaded", 0)] {
        let mut client = server.connect().await;
        client.send(&handshake(LOGIN_INTENT)).await;
        client.send(&hello(name)).await;
        client.read_until(login::clientbound::LOGIN_FINISHED).await;
        client
            .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
            .await;
        assert_eq!(packet_id(&client.read_frame().await), cb::CUSTOM_PAYLOAD);
        let links = client.read_frame().await;
        assert_eq!(packet_id(&links), cb::SERVER_LINKS);
        let mut link = Reader::new(disconnect_body(&links));
        assert_eq!(link.varint(), Ok(1));
        assert_eq!(link.bool(), Ok(true));
        assert_eq!(link.varint(), Ok(0));
        assert_eq!(link.string(128), Ok("https://bugs.example.org"));
        link.finish().unwrap();
        assert_eq!(
            packet_id(&client.read_frame().await),
            cb::UPDATE_ENABLED_FEATURES
        );
        client.read_until(cb::SELECT_KNOWN_PACKS).await;
        client.send(&common::official_known_packs()).await;
        client.read_until(cb::UPDATE_TAGS).await;
        let push = client.read_frame().await;
        assert_eq!(packet_id(&push), cb::RESOURCE_PACK_PUSH);
        let mut body = Reader::new(disconnect_body(&push));
        assert_eq!(body.uuid(), Ok(pack.id));
        assert_eq!(body.string(128), Ok(pack.url.as_str()));
        assert_eq!(body.string(40), Ok(pack.hash.as_str()));
        assert_eq!(body.bool(), Ok(true));
        assert_eq!(body.bool(), Ok(false));
        body.finish().unwrap();
        for action in [3, 4, terminal] {
            let mut answer = vec![sb::RESOURCE_PACK as u8];
            answer.extend_from_slice(pack.id.as_bytes());
            answer.push(action);
            client.send(&frame(&answer)).await;
        }
        let next = client.read_frame().await;
        if terminal == 1 {
            assert_eq!(packet_id(&next), cb::DISCONNECT);
            assert_eq!(
                disconnect_body(&next),
                translated("multiplayer.requiredTexturePrompt.disconnect")
            );
            client.assert_closed().await;
        } else {
            assert_eq!(packet_id(&next), cb::FINISH_CONFIGURATION);
            client.finish_configuration().await;
            client.read_until(play::clientbound::LOGIN).await;
        }
    }
}

/// 官方 `ServerCodeOfConductConfigurationTask`：标签之后、资源包之前发行为准则（按客户端语言
/// 不分大小写找，找不到用 `en_us`），玩家同意以后才推资源包；在别的步骤同意是非法包。
///
/// Vanilla `ServerCodeOfConductConfigurationTask`: the code of conduct follows the tags and
/// precedes the pack (looked up by the client's language case-insensitively, `en_us`
/// otherwise), and the pack is pushed only after the player accepts; accepting at another
/// step is an illegal packet.
#[tokio::test]
async fn the_code_of_conduct_waits_for_consent_before_the_pack() {
    use configuration::{clientbound as cb, serverbound as sb};
    use mc_bamboo_protocol::codec::write_string;
    let pack = mc_bamboo_server::ResourcePackInfo {
        id: Uuid::from_u128(9),
        url: "https://example.org/pack".to_owned(),
        hash: "a".repeat(40),
        required: false,
        prompt: None,
    };
    let server = TestServer::start(ServerConfig {
        resource_pack: Some(pack.clone()),
        code_of_conduct: vec![
            ("de_de".to_owned(), "Sei nett".to_owned()),
            ("en_us".to_owned(), "Be nice".to_owned()),
        ],
        ..small_world()
    })
    .await;
    for (name, language, expected) in [("Klaus", "DE_DE", "Sei nett"), ("Jean", "fr_fr", "Be nice")]
    {
        let mut information = vec![sb::CLIENT_INFORMATION as u8];
        write_string(&mut information, language);
        information.push(2);
        write_varint(&mut information, 0);
        information.extend_from_slice(&[1, 0x7f]);
        write_varint(&mut information, 1);
        information.extend_from_slice(&[0, 1]);
        write_varint(&mut information, 0);
        let mut client = server.connect().await;
        client.send(&handshake(LOGIN_INTENT)).await;
        client.send(&hello(name)).await;
        client.read_until(login::clientbound::LOGIN_FINISHED).await;
        client
            .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
            .await;
        client.send(&frame(&information)).await;
        client.read_until(cb::SELECT_KNOWN_PACKS).await;
        client.send(&common::official_known_packs()).await;
        client.read_until(cb::UPDATE_TAGS).await;
        let conduct = client.read_frame().await;
        assert_eq!(packet_id(&conduct), cb::CODE_OF_CONDUCT);
        let mut body = Reader::new(disconnect_body(&conduct));
        assert_eq!(body.string(32767), Ok(expected));
        body.finish().unwrap();
        client
            .send(&frame(&[sb::ACCEPT_CODE_OF_CONDUCT as u8]))
            .await;
        let push = client.read_frame().await;
        assert_eq!(packet_id(&push), cb::RESOURCE_PACK_PUSH);
        let mut answer = vec![sb::RESOURCE_PACK as u8];
        answer.extend_from_slice(pack.id.as_bytes());
        answer.push(0);
        client.send(&frame(&answer)).await;
        assert_eq!(
            packet_id(&client.read_frame().await),
            cb::FINISH_CONFIGURATION
        );
        // 已经同意过了，再同意一次就是非法包，连接断开。
        // Accepting again after consent is an illegal packet and the connection closes.
        client
            .send(&frame(&[sb::ACCEPT_CODE_OF_CONDUCT as u8]))
            .await;
        client.assert_closed().await;
    }
}

#[tokio::test]
async fn status_samples_respect_listing_preferences_and_hide_online_players() {
    for hide in [false, true] {
        let server = TestServer::start(ServerConfig {
            hide_online_players: hide,
            ..small_world()
        })
        .await;
        let mut listed = server.connect().await;
        listed
            .configure_with(&common::client_information(2), "Listed")
            .await;
        listed.finish_configuration().await;
        listed.read_until(play::clientbound::LOGIN).await;
        let mut anonymous = server.join("Private").await;
        anonymous.read_until(play::clientbound::LOGIN).await;
        let mut pinger = server.connect().await;
        pinger.send(&handshake(STATUS_INTENT)).await;
        pinger.send(&status_request()).await;
        let (_, status) = json_packet(&pinger.read_frame().await);
        let players = &status["players"];
        assert_eq!(players["online"], 2);
        if hide {
            assert!(players.get("sample").is_none());
        } else {
            let sample = players["sample"].as_array().unwrap();
            assert_eq!(sample.len(), 2);
            assert!(sample.iter().any(|row| row["name"] == "Listed"));
            assert!(sample.iter().any(
                |row| row["name"] == "Anonymous Player" && row["id"] == Uuid::nil().to_string()
            ));
        }
    }
}

#[tokio::test]
async fn status_and_play_send_the_same_configured_icon() {
    use base64::{Engine, engine::general_purpose::STANDARD};
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABAAQAAAACCEkxzAAAAD0lEQVR4nGNgGAWjgHwAAAJAAAFZNqEDAAAAAElFTkSuQmCC";
    let bytes = STANDARD.decode(PNG).unwrap();
    let root = std::env::temp_dir().join(format!("bamboo-icon-{}", Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("server-icon.png"), &bytes).unwrap();
    let server = TestServer::start(ServerConfig {
        list_directory: root.clone(),
        motd: "Icon".into(),
        ..small_world()
    })
    .await;
    std::fs::remove_dir_all(root).unwrap();

    let mut ping = server.connect().await;
    ping.send(&handshake(STATUS_INTENT)).await;
    ping.send(&status_request()).await;
    let (_, status) = json_packet(&ping.read_frame().await);
    assert_eq!(status["favicon"], format!("data:image/png;base64,{PNG}"));
    let mut client = server.join("Icon").await;
    let packet = client.read_until(play::clientbound::SERVER_DATA).await;
    let mut body = Reader::new(disconnect_body(&packet));
    assert_eq!(body.bytes(7), Ok(&b"\x08\x00\x04Icon"[..]));
    assert_eq!(body.bool(), Ok(true));
    assert_eq!(body.byte_array(1024), Ok(bytes.as_slice()));
    body.finish().unwrap();
}

#[tokio::test]
async fn a_full_status_sample_covers_twelve_consecutive_joins() {
    let server = TestServer::start(small_world()).await;
    let mut clients = Vec::new();
    for n in 0..14 {
        let mut client = server.connect().await;
        client
            .configure_with(&common::client_information(2), &format!("P{n}"))
            .await;
        client.finish_configuration().await;
        client.read_until(play::clientbound::LOGIN).await;
        clients.push(client);
    }
    let mut pinger = server.connect().await;
    pinger.send(&handshake(STATUS_INTENT)).await;
    pinger.send(&status_request()).await;
    let (_, status) = json_packet(&pinger.read_frame().await);
    let players = &status["players"];
    assert_eq!(players["online"], 14);
    let mut names: Vec<usize> = players["sample"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            row["name"]
                .as_str()
                .unwrap()
                .strip_prefix('P')
                .unwrap()
                .parse()
                .unwrap()
        })
        .collect();
    names.sort_unstable();
    assert_eq!(names.len(), 12);
    assert!(names.windows(2).all(|pair| pair[1] == pair[0] + 1));
}

#[tokio::test]
async fn keep_alive_keeps_the_player_connected() {
    let config = ServerConfig {
        keep_alive_interval: Duration::from_millis(100),
        ..small_world()
    };
    let server = TestServer::start(config).await;
    let mut client = server.join("Kitten").await;
    client.read_chunks(CHUNKS).await;

    for _ in 0..3 {
        let keep_alive = client.read_until(play::clientbound::KEEP_ALIVE).await;
        client.answer_keep_alive(&keep_alive).await;
    }

    assert_eq!(server.handle.online_players().len(), 1);
}

#[tokio::test]
async fn silent_player_is_disconnected_with_a_reason() {
    let config = ServerConfig {
        keep_alive_interval: Duration::from_millis(100),
        ..small_world()
    };
    let server = TestServer::start(config).await;
    let mut client = server.join("Kitten").await;
    client.read_chunks(CHUNKS).await;

    let disconnect = client.read_until(play::clientbound::DISCONNECT).await;

    assert_eq!(
        disconnect_body(&disconnect),
        translated("disconnect.timeout")
    );
    client.assert_closed().await;
    wait_until_empty(&server).await;
}

#[tokio::test]
async fn wrong_keep_alive_answer_disconnects_with_the_timeout_reason() {
    let config = ServerConfig {
        keep_alive_interval: Duration::from_millis(100),
        ..small_world()
    };
    let server = TestServer::start(config).await;
    let mut client = server.join("Kitten").await;
    client.read_chunks(CHUNKS).await;

    client.read_until(play::clientbound::KEEP_ALIVE).await;
    let mut answer = vec![play::serverbound::KEEP_ALIVE as u8];
    answer.extend_from_slice(&(-1i64).to_be_bytes());
    client.send(&frame(&answer)).await;

    let disconnect = client.read_until(play::clientbound::DISCONNECT).await;
    assert_eq!(
        disconnect_body(&disconnect),
        translated("disconnect.timeout")
    );
    client.assert_closed().await;
}

/// 官方 `handleKeepAlive`：当前没在等心跳时，任何 id 都是 `disconnect.timeout`。
///
/// Official `handleKeepAlive`: any id disconnects with `disconnect.timeout` when no
/// challenge is pending.
#[tokio::test]
async fn unsolicited_keep_alive_disconnects_with_the_timeout_reason() {
    let config = ServerConfig {
        // 第一跳在这一跳发出之前，回应都算“没在等”。读完区块用不到这么久。
        // The first challenge has not been sent yet, so a reply is unsolicited.
        // Reading the chunks finishes well inside this interval.
        keep_alive_interval: Duration::from_secs(20),
        ..small_world()
    };
    let server = TestServer::start(config).await;
    let mut client = server.join("Kitten").await;
    client.read_chunks(CHUNKS).await;

    // 服务端的第一跳 id 是 1。如果其实已经在等，这个回应会被接受，测试就会失败。
    // The first challenge id is 1. If one is already pending, this reply is accepted and the test fails.
    let mut answer = vec![play::serverbound::KEEP_ALIVE as u8];
    answer.extend_from_slice(&1i64.to_be_bytes());
    client.send(&frame(&answer)).await;

    let disconnect = client.read_until(play::clientbound::DISCONNECT).await;
    assert_eq!(
        disconnect_body(&disconnect),
        translated("disconnect.timeout")
    );
    client.assert_closed().await;
}

#[tokio::test]
async fn unknown_play_packets_are_ignored() {
    let config = ServerConfig {
        keep_alive_interval: Duration::from_millis(100),
        ..small_world()
    };
    let server = TestServer::start(config).await;
    let mut client = server.join("Kitten").await;
    client.read_chunks(CHUNKS).await;

    client
        .send(&frame(&[play::serverbound::CLIENT_TICK_END as u8]))
        .await;
    client
        .send(&frame(&[play::serverbound::PLAYER_LOADED as u8]))
        .await;

    let keep_alive = client.read_until(play::clientbound::KEEP_ALIVE).await;
    assert_eq!(packet_id(&keep_alive), play::clientbound::KEEP_ALIVE);
}

/// 满员时普通玩家被拒、`bypassesPlayerLimit` 为真的 OP 能进、为假的 OP 不能进。
async fn full_server_case(ops: &str, name: &str, bypasses: bool) {
    let lists = std::env::temp_dir().join(format!("bamboo-full-ops-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&lists).unwrap();
    std::fs::write(lists.join("ops.json"), ops).unwrap();
    let config = ServerConfig {
        max_players: 1,
        view_distance: VIEW_DISTANCE,
        list_directory: lists.clone(),
        ..ServerConfig::default()
    };
    let server = TestServer::start(config).await;
    let _first = server.join("Kitten").await;

    let mut second = server.connect().await;
    second.send(&handshake(LOGIN_INTENT)).await;
    second.send(&hello(name)).await;
    let payload = second.read_frame().await;
    if bypasses {
        assert_eq!(packet_id(&payload), login::clientbound::LOGIN_FINISHED);
        // 连接层放行还不够，权威名单复查也得放行：走完配置进到 Play 才算真的进服。
        second
            .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
            .await;
        second
            .read_until(configuration::clientbound::SELECT_KNOWN_PACKS)
            .await;
        second.send(&common::official_known_packs()).await;
        second
            .read_until(configuration::clientbound::FINISH_CONFIGURATION)
            .await;
        second.finish_configuration().await;
        let login = second.read_until(play::clientbound::LOGIN).await;
        assert_eq!(packet_id(&login), play::clientbound::LOGIN);
    } else {
        let (id, reason) = json_packet(&payload);
        assert_eq!(id, login::clientbound::LOGIN_DISCONNECT);
        assert_eq!(reason["translate"], "multiplayer.disconnect.server_full");
    }
    let _ = std::fs::remove_dir_all(&lists);
}

#[tokio::test]
async fn full_server_refuses_with_a_message() {
    full_server_case("[]", "Bamboo", false).await;
}

#[tokio::test]
async fn an_op_with_bypasses_player_limit_gets_into_a_full_server() {
    let uuid = common::player::offline_uuid("Bypass");
    let ops =
        format!(r#"[{{"uuid":"{uuid}","name":"Bypass","level":4,"bypassesPlayerLimit":true}}]"#);
    full_server_case(&ops, "Bypass", true).await;
}

#[tokio::test]
async fn an_op_without_bypasses_player_limit_is_refused_by_a_full_server() {
    let uuid = common::player::offline_uuid("Plain");
    let ops =
        format!(r#"[{{"uuid":"{uuid}","name":"Plain","level":4,"bypassesPlayerLimit":false}}]"#);
    full_server_case(&ops, "Plain", false).await;
}

/// 官方 `ServerLoginPacketListenerImpl.tick` 在 600 刻（30 秒）时说 `slow_login`，
/// Bamboo 的进服时限到点时也说这句话。
#[tokio::test]
async fn a_slow_login_is_told_why_it_was_dropped() {
    let config = ServerConfig {
        pre_play_timeout: Duration::from_millis(200),
        ..small_world()
    };
    let server = TestServer::start(config).await;
    let mut client = server.connect().await;

    // 握手说了要登录，然后什么都不发：官方的 600 刻就是从这里开始算的。
    client.send(&handshake(LOGIN_INTENT)).await;

    let (id, reason) = json_packet(&client.read_frame().await);
    assert_eq!(id, login::clientbound::LOGIN_DISCONNECT);
    assert_eq!(reason["translate"], "multiplayer.disconnect.slow_login");
    client.assert_closed().await;
}

/// 还没说要登录的连接直接断开，官方的登录时限也管不到它。
#[tokio::test]
async fn a_connection_that_never_handshakes_is_dropped_silently() {
    let config = ServerConfig {
        pre_play_timeout: Duration::from_millis(200),
        ..small_world()
    };
    let server = TestServer::start(config).await;
    let mut client = server.connect().await;

    client.assert_closed().await;
}

/// 官方把异常写进断开原因（`Connection.exceptionCaught`），玩家看得到为什么进不来。
///
/// Vanilla puts the exception into the disconnect reason (`Connection.exceptionCaught`), so the
/// player sees why they cannot join.
#[tokio::test]
async fn invalid_names_are_refused_with_the_vanilla_reason() {
    let server = TestServer::start(small_world()).await;
    for (name, exception) in [
        (
            "has space",
            "java.lang.IllegalStateException: Invalid characters in username",
        ),
        (
            "竹子",
            "java.lang.IllegalStateException: Invalid characters in username",
        ),
        (
            "seventeen_chars_x",
            "io.netty.handler.codec.DecoderException: Failed to decode packet 'serverbound/minecraft:hello'",
        ),
    ] {
        let mut client = server.connect().await;
        client.send(&handshake(LOGIN_INTENT)).await;
        client.send(&hello(name)).await;
        let (id, reason) = json_packet(&client.read_frame().await);
        assert_eq!(id, login::clientbound::LOGIN_DISCONNECT);
        assert_eq!(
            reason,
            serde_json::json!({
                "translate": "disconnect.genericReason",
                "with": [format!("Internal Exception: {exception}")],
            })
        );
        client.assert_closed().await;
    }
    assert!(server.handle.online_players().is_empty());
}

#[tokio::test]
async fn other_protocol_versions_are_told_which_version_to_use() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.connect().await;

    client
        .send(&handshake_with_protocol(776, LOGIN_INTENT))
        .await;
    // 登录包在服务端已经回应之后才到。未读的输入不能触发 reset，
    // 否则发给客户端的提示可能会被丢掉。
    sleep(Duration::from_millis(100)).await;
    client.send(&hello("Kitten")).await;

    let (id, reason) = json_packet(&client.read_frame().await);
    assert_eq!(id, login::clientbound::LOGIN_DISCONNECT);
    assert_eq!(
        reason,
        serde_json::json!({
            "translate": "multiplayer.disconnect.incompatible", "with": ["26.3"]
        })
    );
}

#[tokio::test]
async fn transfer_intent_is_refused() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.connect().await;

    client.send(&handshake(3)).await;

    let (id, reason) = json_packet(&client.read_frame().await);
    assert_eq!(id, login::clientbound::LOGIN_DISCONNECT);
    assert_eq!(
        reason["translate"],
        "multiplayer.disconnect.transfers_disabled"
    );
}

#[tokio::test]
async fn accepted_transfer_enters_play_without_server_data() {
    let server = TestServer::start_on_port(
        Some(0),
        ServerConfig {
            accepts_transfers: true,
            ..small_world()
        },
        34289,
    )
    .await;
    let mut client = server.connect().await;
    client.send(&handshake(3)).await;
    client.send(&hello("Kitten")).await;
    client.configure_after_hello(&[]).await;
    client.finish_configuration().await;
    assert_eq!(
        packet_id(&client.read_frame().await),
        play::clientbound::LOGIN
    );
    loop {
        let id = packet_id(&client.read_frame().await);
        assert_ne!(id, play::clientbound::SERVER_DATA);
        if id == play::clientbound::SET_CHUNK_CACHE_CENTER {
            break;
        }
    }
}

#[tokio::test]
async fn transfer_checks_protocol_after_checking_acceptance() {
    for (accepts_transfers, protocol, reason, port) in [
        (
            false,
            753,
            "multiplayer.disconnect.transfers_disabled",
            34290,
        ),
        (true, 753, "multiplayer.disconnect.outdated_client", 34291),
        (true, 754, "multiplayer.disconnect.incompatible", 34292),
    ] {
        let server = TestServer::start_on_port(
            Some(0),
            ServerConfig {
                accepts_transfers,
                ..small_world()
            },
            port,
        )
        .await;
        let mut client = server.connect().await;
        client.send(&handshake_with_protocol(protocol, 3)).await;
        let (id, body) = json_packet(&client.read_frame().await);
        assert_eq!(id, login::clientbound::LOGIN_DISCONNECT);
        assert_eq!(body["translate"], reason);
        if accepts_transfers {
            assert_eq!(body["with"], serde_json::json!(["26.3"]));
        }
    }
}

#[tokio::test]
async fn client_without_the_official_packs_receives_all_definitions() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.connect().await;
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Kitten")).await;
    client.read_frame().await;
    client
        .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
        .await;
    client
        .read_until(configuration::clientbound::SELECT_KNOWN_PACKS)
        .await;

    let mut no_packs = vec![configuration::serverbound::SELECT_KNOWN_PACKS as u8];
    write_varint(&mut no_packs, 0);
    client.send(&frame(&no_packs)).await;

    let mut entries = 0;
    for registry in mc_bamboo_data::registries::SYNCED_REGISTRIES {
        let payload = client.read_frame().await;
        let mut body = mc_bamboo_protocol::components::cursor::Cursor::new(&payload);
        assert_eq!(body.varint(), Ok(configuration::clientbound::REGISTRY_DATA));
        assert_eq!(body.identifier().unwrap(), registry.name);
        assert_eq!(body.varint(), Ok(registry.entries.len() as i32));
        for &name in registry.entries {
            assert_eq!(body.identifier().unwrap(), name);
            assert_eq!(body.bool(), Ok(true));
            body.nbt_tag().unwrap();
            entries += 1;
        }
        body.finish().unwrap();
    }
    assert_eq!(entries, 432);
    assert_eq!(
        packet_id(&client.read_frame().await),
        configuration::clientbound::UPDATE_TAGS
    );
    assert_eq!(
        packet_id(&client.read_frame().await),
        configuration::clientbound::FINISH_CONFIGURATION
    );
    client.finish_configuration().await;
    assert_eq!(
        packet_id(&client.read_frame().await),
        play::clientbound::LOGIN
    );
}

#[tokio::test]
async fn finishing_configuration_too_early_closes_the_connection() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.connect().await;
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Kitten")).await;
    client.read_frame().await;
    client
        .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
        .await;
    client
        .send(&frame(&[
            configuration::serverbound::FINISH_CONFIGURATION as u8
        ]))
        .await;

    wait_until_empty(&server).await;
}

#[tokio::test]
async fn shutdown_tells_players_why_they_are_leaving() {
    let mut server = TestServer::start(small_world()).await;
    let mut client = server.join("Kitten").await;
    client.read_chunks(CHUNKS).await;

    let shutdown = async {
        server.shutdown().await;
    };
    let read = async {
        let disconnect = client.read_until(play::clientbound::DISCONNECT).await;
        assert_eq!(
            disconnect_body(&disconnect),
            translated("multiplayer.disconnect.server_shutdown")
        );
        drop(client);
    };
    tokio::join!(shutdown, read);
}

/// `addOptionalTasks`：标签之后先发行为准则（按玩家语言小写后挑），同意之后才推资源包；
/// 没打开行为准则时同意包是非法的。
///
/// `addOptionalTasks`: after the tags the code of conduct comes first (picked by the player's
/// language lowercased), and the resource pack is pushed only after accepting; without a code
/// of conduct the accept packet is illegal.
#[tokio::test]
async fn configuration_shows_the_code_of_conduct_before_the_pack() {
    use configuration::{clientbound as cb, serverbound as sb};
    let base = std::fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("bamboo-join-conduct-{}", std::process::id()));
    let dir = base.join("codeofconduct");
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("en_us.txt"), "Be kind\n").unwrap();
    std::fs::write(dir.join("de_de.txt"), "Sei nett\n").unwrap();
    let pack = mc_bamboo_server::ResourcePackInfo {
        id: Uuid::from_u128(7),
        url: "https://example.org/pack".to_owned(),
        hash: String::new(),
        required: false,
        prompt: None,
    };
    let server = TestServer::start(ServerConfig {
        code_of_conduct_directory: Some(dir),
        resource_pack: Some(pack.clone()),
        ..small_world()
    })
    .await;
    let mut client = server.connect().await;
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Leser")).await;
    client.read_until(login::clientbound::LOGIN_FINISHED).await;
    client
        .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
        .await;
    // 语言写成大写的 `DE_DE`，官方先小写再查。
    // The language is upper-case `DE_DE`; vanilla lowercases it before the lookup.
    let mut information = common::client_information(2);
    let at = information
        .windows(5)
        .position(|window| window == b"en_us")
        .unwrap();
    information[at..at + 5].copy_from_slice(b"DE_DE");
    client.send(&information).await;
    client.read_until(cb::SELECT_KNOWN_PACKS).await;
    client.send(&common::official_known_packs()).await;
    client.read_until(cb::UPDATE_TAGS).await;
    let conduct = client.read_frame().await;
    assert_eq!(packet_id(&conduct), cb::CODE_OF_CONDUCT);
    let mut body = Reader::new(disconnect_body(&conduct));
    assert_eq!(body.string(32767), Ok("Sei nett"));
    body.finish().unwrap();
    client
        .send(&frame(&[sb::ACCEPT_CODE_OF_CONDUCT as u8]))
        .await;
    assert_eq!(
        packet_id(&client.read_frame().await),
        cb::RESOURCE_PACK_PUSH
    );
    let mut answer = vec![sb::RESOURCE_PACK as u8];
    answer.extend_from_slice(pack.id.as_bytes());
    answer.push(0);
    client.send(&frame(&answer)).await;
    assert_eq!(
        packet_id(&client.read_frame().await),
        cb::FINISH_CONFIGURATION
    );
    client.finish_configuration().await;
    client.read_until(play::clientbound::LOGIN).await;
    drop(client);
    drop(server);
    let _ = std::fs::remove_dir_all(&base);

    let server = TestServer::start(small_world()).await;
    let mut client = server.connect().await;
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Eager")).await;
    client.read_until(login::clientbound::LOGIN_FINISHED).await;
    client
        .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
        .await;
    client
        .send(&frame(&[sb::ACCEPT_CODE_OF_CONDUCT as u8]))
        .await;
    client.assert_closed_after_reading().await;
}

#[tokio::test]
async fn unexpected_query_at_login_is_rejected_with_a_translation() {
    let server = TestServer::start(small_world()).await;
    for payload in [
        &[login::serverbound::COOKIE_RESPONSE as u8, 1, b'k', 0][..],
        &[login::serverbound::CUSTOM_QUERY_ANSWER as u8, 0, 0],
    ] {
        let mut client = server.connect().await;
        client.send(&handshake(LOGIN_INTENT)).await;
        client.send(&frame(payload)).await;
        let (id, reason) = json_packet(&client.read_frame().await);
        assert_eq!(id, login::clientbound::LOGIN_DISCONNECT);
        assert_eq!(
            reason["translate"],
            "multiplayer.disconnect.unexpected_query_response"
        );
    }
}

#[tokio::test]
async fn unexpected_query_in_configuration_uses_the_configuration_disconnect() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.connect().await;
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Kitten")).await;
    client.read_until(login::clientbound::LOGIN_FINISHED).await;
    client
        .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
        .await;
    client
        .read_until(configuration::clientbound::SELECT_KNOWN_PACKS)
        .await;
    client
        .send(&frame(&[
            configuration::serverbound::COOKIE_RESPONSE as u8,
            1,
            b'k',
            1,
            1,
            42,
        ]))
        .await;
    let packet = client.read_frame().await;
    assert_eq!(packet_id(&packet), configuration::clientbound::DISCONNECT);
    assert_eq!(
        disconnect_body(&packet),
        translated("multiplayer.disconnect.unexpected_query_response")
    );
}

#[tokio::test]
async fn unexpected_query_in_play_is_rejected_without_waiting_for_a_tick() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.join("Kitten").await;
    client.read_chunks(CHUNKS).await;
    client
        .send(&frame(&[
            play::serverbound::COOKIE_RESPONSE as u8,
            1,
            b'k',
            0,
        ]))
        .await;
    let packet = client.read_until(play::clientbound::DISCONNECT).await;
    assert_eq!(
        disconnect_body(&packet),
        translated("multiplayer.disconnect.unexpected_query_response")
    );
}

#[tokio::test]
async fn unexpected_configuration_ack_reports_the_protocol_error() {
    let server = TestServer::start(small_world()).await;
    let mut client = server.join("Kitten").await;
    client.read_chunks(CHUNKS).await;
    client
        .send(&frame(&[
            play::serverbound::CONFIGURATION_ACKNOWLEDGED as u8
        ]))
        .await;
    let packet = client.read_until(play::clientbound::DISCONNECT).await;
    let mut expected = Vec::new();
    mc_bamboo_protocol::text::Component::translate("disconnect.genericReason", [
        "Internal Exception: java.lang.IllegalStateException: Client acknowledged config, but none was requested".into(),
    ]).write(&mut expected);
    assert_eq!(disconnect_body(&packet), expected);
}

#[tokio::test]
async fn configuration_keep_alive_covers_the_known_packs_wait() {
    use configuration::{clientbound as cb, serverbound as sb};

    let server = TestServer::start(ServerConfig {
        keep_alive_interval: Duration::from_millis(250),
        ..small_world()
    })
    .await;
    let mut client = server.connect().await;
    client.send(&handshake(LOGIN_INTENT)).await;
    client.send(&hello("Kitten")).await;
    client.read_until(login::clientbound::LOGIN_FINISHED).await;
    client
        .send(&frame(&[login::serverbound::LOGIN_ACKNOWLEDGED as u8]))
        .await;
    client.read_until(cb::SELECT_KNOWN_PACKS).await;
    for correct in [true, false] {
        let heartbeat = client.read_frame().await;
        assert_eq!(packet_id(&heartbeat), cb::KEEP_ALIVE);
        let mut answer = vec![sb::KEEP_ALIVE as u8];
        answer.extend_from_slice(disconnect_body(&heartbeat));
        assert_eq!(answer.len(), 9);
        if !correct {
            answer[8] ^= 1;
        }
        client.send(&frame(&answer)).await;
    }
    let packet = client.read_frame().await;
    assert_eq!(packet_id(&packet), cb::DISCONNECT);
    assert_eq!(disconnect_body(&packet), translated("disconnect.timeout"));
}
