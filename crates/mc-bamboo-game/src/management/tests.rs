use super::*;
use crate::command::test_support::{Scene, describe};
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::packet::play::GameMode;

/// 场景里的玩家都进全服名单（真服务端进服时做的事）。
///
/// Put the scene's players on the roster, as a real join does.
pub(super) fn scene(names: &[(&str, u8)]) -> Scene {
    let mut scene = Scene::new(names);
    let entries: Vec<_> = scene
        .region
        .players
        .iter()
        .map(|(id, player)| (*id, player.uuid, player.name.clone()))
        .collect();
    for (id, uuid, name) in entries {
        scene.global.add_player(
            id,
            crate::global::RosterEntry {
                uuid,
                name,
                properties: Vec::new(),
                game_mode: GameMode::Creative,
                latency: 0,
                permission_level: 0,
                joined_ms: 0,
                show_hat: true,
                chat_session: None,
            },
        );
    }
    enable(&mut scene, |_| {});
    scene
}

fn enable(scene: &mut Scene, send: impl Fn(Notification) + Send + Sync + 'static) {
    let network = NetworkSettings {
        motd: String::new(),
        max_players: 20,
        transfers: false,
        replies: true,
        hide_players: false,
        heartbeat: 0,
    };
    scene.global.management = Some(Box::new(Service::new(send)));
    scene.global.live_settings = Some(Box::new(LiveSettings::new(network)));
}

fn invoke(scene: &mut Scene, method: &str, argument: Value) -> Response {
    for (_, sink) in &scene.players {
        sink.take_frames();
    }

    let reply = call(&mut scene.global, &mut scene.region, method, &argument);
    scene.region.links.flush();
    scene.received = scene
        .players
        .iter()
        .map(|(_, sink)| sink.take_frames())
        .collect();
    reply
}

pub(super) fn kicked_with(scene: &Scene, index: usize) -> Option<String> {
    scene
        .packets(index, clientbound::DISCONNECT)
        .next()
        .map(|body| {
            let mut nbt = mc_bamboo_nbt::Reader::new(body, mc_bamboo_nbt::Accounter::unlimited());
            describe(&nbt.tag().expect("断线原因是文本"))
        })
}

#[test]
fn allowlist_resolves_online_names_and_offline_uuids_and_kicks_on_removal() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    let alex = scene.region.players[&scene.id(0)].uuid;

    let list = invoke(
        &mut scene,
        "allowlist/add",
        json!([{"name":"alex"},{"name":"Notch"}]),
    )
    .unwrap();
    let offline = crate::command::admin::offline_uuid("Notch");
    let mut actual = list.as_array().unwrap().clone();
    actual.sort_by_key(|entry| entry["id"].to_string());
    let mut expected = vec![player(alex, "Alex"), player(offline, "Notch")];
    expected.sort_by_key(|entry| entry["id"].to_string());
    assert_eq!(actual, expected);
    assert!(scene.region.admin_changes.whitelist);
    scene.global.admin.using_whitelist = true;
    scene.global.admin.enforce_whitelist = true;
    invoke(&mut scene, "allowlist/set", json!([{"name":"Notch"}])).unwrap();
    assert_eq!(
        kicked_with(&scene, 0).as_deref(),
        Some("multiplayer.disconnect.not_whitelisted")
    );
    assert_eq!(
        kicked_with(&scene, 1).as_deref(),
        Some("multiplayer.disconnect.not_whitelisted")
    );
    assert_eq!(
        scene
            .global
            .admin
            .whitelist
            .keys()
            .copied()
            .collect::<Vec<_>>(),
        [offline]
    );
}

#[test]
fn online_mode_skips_names_nobody_has_seen() {
    let mut scene = scene(&[("Alex", 0)]);
    scene.region.online_mode = true;

    assert_eq!(
        invoke(&mut scene, "allowlist/add", json!([{"name":"Notch"}])).unwrap(),
        json!([])
    );
}

#[test]
fn bans_fill_the_vanilla_defaults_and_kick_the_banned_player() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    let alex = scene.region.players[&scene.id(0)].uuid;
    let bans = invoke(&mut scene, "bans/add", json!([{"player":{"name":"Alex"}}])).unwrap();
    assert_eq!(
        bans,
        json!([{"player":player(alex,"Alex"),"source":"Management server"}])
    );
    assert_eq!(scene.global.admin.player_bans[&alex].entry.reason, None);
    assert_eq!(
        kicked_with(&scene, 0).as_deref(),
        Some("multiplayer.disconnect.banned")
    );
    assert_eq!(kicked_with(&scene, 1), None);
    let bans = invoke(
        &mut scene,
        "bans/set",
        json!([{"player":{"name":"Alex"},"reason":"grief","expires":"2100-01-01T00:00:00Z"}]),
    )
    .unwrap();
    assert_eq!(bans[0]["reason"], "grief");
    assert_eq!(
        scene.global.admin.player_bans[&alex].entry.expires_millis,
        Some(4_102_444_800_000)
    );
    assert_eq!(
        invoke(&mut scene, "bans/remove", json!([{"name":"Alex"}])).unwrap(),
        json!([])
    );
}

#[test]
fn ip_bans_need_a_valid_address_or_an_online_player_with_one() {
    let mut scene = scene(&[("Alex", 0)]);
    let reply=invoke(&mut scene,"ip_bans/add",json!([{"ip":"not an ip"},{"player":{"name":"Alex"}},{"ip":"10.0.0.1","reason":"spam","source":"panel"}])).unwrap();
    assert_eq!(
        reply,
        json!([{"ip":"10.0.0.1","reason":"spam","source":"panel"}])
    );
    assert!(scene.region.admin_changes.ip_bans);
}

#[test]
fn operators_default_to_the_configured_level_and_update_online_permissions() {
    let mut scene = scene(&[("Alex", 0)]);
    scene.global.properties.op_permission_level = 3;
    let alex = scene.region.players[&scene.id(0)].uuid;
    let reply = invoke(
        &mut scene,
        "operators/add",
        json!([{"player":{"name":"Alex"}}]),
    )
    .unwrap();
    assert_eq!(
        reply,
        json!([{"player":player(alex,"Alex"),"permissionLevel":3,"bypassesPlayerLimit":false}])
    );
    let p = &scene.region.players[&scene.id(0)];
    assert_eq!((p.permission_level, p.is_op), (3, true));
    assert!(scene.packets(0, clientbound::COMMANDS).next().is_some());
    invoke(&mut scene, "operators/remove", json!([{"name":"Alex"}])).unwrap();
    let p = &scene.region.players[&scene.id(0)];
    assert_eq!((p.permission_level, p.is_op), (0, false));
    assert!(scene.global.admin.ops.is_empty());
}

#[test]
fn kick_reports_only_online_players_and_uses_the_default_reason() {
    let mut scene = scene(&[("Alex", 0)]);
    let kicked = invoke(
        &mut scene,
        "players/kick",
        json!([{"player":{"name":"Alex"}},{"player":{"name":"Ghost"},"message":{"literal":"bye"}}]),
    )
    .unwrap();
    assert_eq!(kicked, json!([{"name":"Alex"}]));
    assert_eq!(
        kicked_with(&scene, 0).as_deref(),
        Some("multiplayer.disconnect.kicked")
    );
}

#[test]
fn system_messages_need_a_message_and_a_non_empty_receiver_list() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    assert_eq!(
        invoke(
            &mut scene,
            "server/system_message",
            json!({"message":{},"overlay":false})
        ),
        Ok(json!(false))
    );
    assert_eq!(
        invoke(
            &mut scene,
            "server/system_message",
            json!({"message":{"literal":"hello"},"overlay":false,"receivingPlayers":[]})
        ),
        Ok(json!(false))
    );
    assert_eq!(
        invoke(
            &mut scene,
            "server/system_message",
            json!({"message":{"literal":"hello"},"overlay":false,"receivingPlayers":[{"name":"Steve"}]})
        ),
        Ok(json!(true))
    );
    assert!(scene.messages(0).is_empty());
    assert_eq!(scene.messages(1), ["hello"]);
}

#[test]
fn settings_read_back_after_writing_and_force_the_game_mode() {
    let mut scene = scene(&[("Alex", 0)]);
    assert_eq!(
        invoke(&mut scene, "serversettings/difficulty/set", json!("hard")),
        Ok(json!("hard"))
    );
    assert!(
        scene
            .packets(0, clientbound::CHANGE_DIFFICULTY)
            .next()
            .is_some()
    );
    assert_eq!(
        invoke(&mut scene, "serversettings/autosave/set", json!(false)),
        Ok(json!(false))
    );
    assert_eq!(scene.global.save_requests, [SaveCommand::SaveOff]);
    scene.global.properties.force_game_mode = true;
    invoke(
        &mut scene,
        "serversettings/game_mode/set",
        json!("adventure"),
    )
    .unwrap();
    assert_eq!(
        scene.region.players[&scene.id(0)].game_mode,
        GameMode::Adventure
    );
    assert_eq!(
        invoke(&mut scene, "serversettings/game_mode", Value::Null),
        Ok(json!("adventure"))
    );
}

#[test]
fn simulation_distance_changes_are_broadcast() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    assert_eq!(
        invoke(
            &mut scene,
            "serversettings/simulation_distance/set",
            json!(6)
        ),
        Ok(json!(6))
    );
    assert_eq!(
        scene.global.ticket_requests,
        [mc_bamboo_world::director::TicketOp::SimulationDistance(6)]
    );
    for index in 0..2 {
        let bodies: Vec<&[u8]> = scene
            .packets(index, clientbound::SET_SIMULATION_DISTANCE)
            .collect();
        assert_eq!(bodies, [&[6_u8][..]]);
    }
}

/// `PlayerList.setViewDistance`：广播原值的 `set_chunk_cache_radius`，回复也是原值
/// （`getViewDistance` 读不夹的字段）；票表收到夹到 2..=32 的值（`ChunkMap`）。
///
/// `PlayerList.setViewDistance`: broadcast `set_chunk_cache_radius` with the raw value and
/// reply with it (`getViewDistance` reads the unclamped field); the tickets get the value
/// clamped to 2..=32 (`ChunkMap`).
#[test]
fn view_distance_changes_are_broadcast_and_queued_clamped() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    assert_eq!(
        invoke(&mut scene, "serversettings/view_distance/set", json!(40)),
        Ok(json!(40))
    );
    for index in 0..2 {
        let bodies: Vec<&[u8]> = scene
            .packets(index, clientbound::SET_CHUNK_CACHE_RADIUS)
            .collect();
        assert_eq!(bodies, [&[40_u8][..]]);
    }
    assert_eq!(
        scene.global.ticket_requests,
        [mc_bamboo_world::director::TicketOp::ViewDistance(32)]
    );
}

#[test]
fn game_rule_updates_check_the_rule_and_its_type_and_notify() {
    let mut scene = scene(&[("Alex", 0)]);
    let (tx, rx) = std::sync::mpsc::channel();
    enable(&mut scene, move |notice| tx.send(notice).unwrap());
    assert!(
        invoke(
            &mut scene,
            "gamerules/update",
            json!({"key":"minecraft:no_such_rule","value":true})
        )
        .is_err()
    );
    assert!(
        invoke(
            &mut scene,
            "gamerules/update",
            json!({"key":"minecraft:keep_inventory","value":1})
        )
        .is_err()
    );
    let rule = json!({"type":"boolean","key":"minecraft:keep_inventory","value":true});
    assert_eq!(
        invoke(
            &mut scene,
            "gamerules/update",
            json!({"key":"minecraft:keep_inventory","value":true})
        ),
        Ok(rule.clone())
    );
    assert_eq!(
        rx.try_iter().collect::<Vec<_>>(),
        [notification("gamerules/updated", Some(rule))]
    );
    let rules = invoke(&mut scene, "gamerules", Value::Null).unwrap();
    assert_eq!(
        rules.as_array().unwrap().len(),
        RULES.iter().filter(|rule| rule.enabled).count()
    );
}

#[test]
fn dtos_decode_with_optional_fields_and_defaults() {
    let mut scene = scene(&[("Alex", 0)]);
    let id = scene.region.players[&scene.id(0)].uuid;
    let bans = invoke(
        &mut scene,
        "bans/add",
        json!([{"player":{"name":"Alex"},"expires":"2100-01-01T00:00:00Z"}]),
    )
    .unwrap();
    assert_eq!(
        bans,
        json!([{"player":player(id,"Alex"),"expires":"2100-01-01T00:00:00Z","source":"Management server"}])
    );
    assert_eq!(
        scene.global.admin.player_bans[&id].entry.expires_millis,
        Some(4_102_444_800_000)
    );
    let value = json!({"message":{"translatable":"chat.type.text","translatableParams":["a","b"],"literal":"x"},"overlay":true});
    assert_eq!(
        message(&value["message"]),
        Some(Component::translate(
            "chat.type.text",
            ["a".into(), "b".into()]
        ))
    );
    assert_eq!(
        invoke(&mut scene, "server/system_message", value),
        Ok(json!(true))
    );
    assert_eq!(
        invoke(
            &mut scene,
            "operators/add",
            json!([{"player":{},"permissionLevel":9}])
        ),
        Ok(json!([]))
    );
    assert_eq!(
        invoke(
            &mut scene,
            "operators/add",
            json!([{"player":{"name":"Alex"},"permissionLevel":9}])
        )
        .unwrap()[0]["permissionLevel"],
        4
    );
    assert!(invoke(&mut scene, "server/save", json!("yes")).is_err());
    assert_eq!(
        invoke(&mut scene, "serversettings/difficulty/set", json!("hard")),
        Ok(json!("hard"))
    );
}

#[test]
fn results_encode_in_the_codec_field_order() {
    let mut scene = scene(&[]);
    let ban = lists::ban(
        Some(Uuid::nil()),
        &crate::admin::BanListEntry {
            name: "Alex".into(),
            entry: crate::admin::BanEntry {
                reason: Some("Banned by an operator.".into()),
                source: "Management server".into(),
                created: String::new(),
                expires: None,
                expires_millis: Some(4_102_444_800_123),
            },
        },
    );
    assert_eq!(
        ban.to_string(),
        r#"{"player":{"id":"00000000-0000-0000-0000-000000000000","name":"Alex"},"reason":"Banned by an operator.","source":"Management server","expires":"2100-01-01T00:00:00.123Z"}"#
    );
    assert_eq!(
        invoke(&mut scene, "server/status", Value::Null)
            .unwrap()
            .to_string(),
        format!(
            r#"{{"started":true,"version":{{"name":"{}","protocol":{}}}}}"#,
            GAME_VERSION, PROTOCOL_VERSION
        )
    );
    assert_eq!(
        invoke(
            &mut scene,
            "gamerules/update",
            json!({"key":"minecraft:keep_inventory","value":true})
        )
        .unwrap()
        .to_string(),
        r#"{"type":"boolean","key":"minecraft:keep_inventory","value":true}"#
    );
    assert_eq!(
        notification("server/saving", None).to_string(),
        r#"{"jsonrpc":"2.0","method":"minecraft:notification/server/saving"}"#
    );
}
