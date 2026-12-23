use super::*;
use crate::command::test_support::{Scene, describe};
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::packet::play::GameMode;

/// 场景里的玩家都进全服名单（真服务端进服时做的事）。
///
/// Put the scene's players on the roster, as a real join does.
fn scene(names: &[(&str, u8)]) -> Scene {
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

fn enable(scene: &mut Scene, send: impl Fn(Event) + Send + Sync + 'static) {
    let network = NetworkSettings {
        motd: String::new(),
        max_players: 20,
        transfers: false,
        replies: true,
        hide_players: false,
        heartbeat: 0,
    };
    scene.global.management = Some(Box::new(Service::new(network, send)));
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

fn kicked_with(scene: &Scene, index: usize) -> Option<String> {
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
    enable(&mut scene, move |e| {
        if let Event::Notification(v) = e {
            tx.send(v).unwrap();
        }
    });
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

fn roster(scene: &mut Scene, argument: Value) -> Response {
    invoke(scene, roster::METHOD, argument)
}

fn names(view: &Value, list: &str) -> Vec<String> {
    let entries = view[list].as_array().unwrap();
    let name = |entry: &Value| entry["name"].as_str().unwrap().to_owned();
    entries.iter().map(name).collect()
}

/// 四份名单一次看全；加、删各走一遍，存盘标记和踢人都跟上。
///
/// One view of all four lists; adding and removing marks the file and kicks.
#[test]
fn the_players_page_changes_one_entry_and_gets_every_list_back() {
    let mut scene = scene(&[("Alex", 0), ("Steve", 0)]);
    let steve = scene.region.players[&scene.id(1)].uuid.to_string();

    let view = roster(
        &mut scene,
        json!({"list":"operators","action":"add","id":steve}),
    )
    .unwrap();
    assert_eq!(view["operators"][0]["name"], "Steve");
    assert_eq!(view["operators"][0]["level"], 4);
    assert!(scene.region.admin_changes.ops);

    let ban = json!({"list":"bans","action":"add","name":"alex","reason":"偷东西 @a"});
    let view = roster(&mut scene, ban).unwrap();
    assert_eq!(names(&view, "bans"), ["Alex"]);
    assert_eq!(view["bans"][0]["reason"], "偷东西 @a");
    assert_eq!(view["bans"][0]["source"], "Server");
    assert_eq!(
        kicked_with(&scene, 0).as_deref(),
        Some("multiplayer.disconnect.banned")
    );

    let add = json!({"list":"allowlist","action":"add","name":"Notch"});
    let view = roster(&mut scene, add).unwrap();
    let notch = crate::command::admin::offline_uuid("Notch");
    assert_eq!(view["whitelist"][0]["id"], json!(notch.to_string()));
    assert_eq!(view["whitelistOn"], false);
    assert_eq!(names(&view, "operators"), ["Steve"]);

    let remove = json!({"list":"operators","action":"remove","id":steve});
    assert_eq!(roster(&mut scene, remove).unwrap()["operators"], json!([]));
    assert!(scene.global.admin.ops.is_empty());
}

/// 正版服上很久没来、档案缓存里已经没有的人：管理端口照官方删不掉，这里按 UUID 删得掉。
///
/// Someone the profile cache of an online-mode server forgot: the management port follows
/// vanilla and removes nothing, this removes by UUID.
#[test]
fn a_forgotten_player_can_still_be_removed_from_every_list() {
    let mut scene = scene(&[("Alex", 0)]);
    scene.region.online_mode = true;
    let gone = NameAndId {
        uuid: Uuid::from_u128(7),
        name: "Gone".into(),
    };
    scene.global.admin.whitelist_player(gone.clone());
    scene.global.admin.op_player(gone.clone(), 2);
    let ban = crate::admin::BanListEntry {
        name: gone.name.clone(),
        entry: crate::admin::BanEntry {
            created: String::new(),
            source: "Server".into(),
            expires: None,
            expires_millis: None,
            reason: None,
        },
    };
    scene.global.admin.ban_player(gone.uuid, ban.clone());
    scene.global.admin.ban_ip("192.0.2.7".into(), ban);

    let left = invoke(
        &mut scene,
        "bans/remove",
        json!([{"id":gone.uuid.to_string()}]),
    )
    .unwrap();
    assert_eq!(left.as_array().unwrap().len(), 1, "vanilla keeps it");

    for list in ["allowlist", "operators", "bans"] {
        roster(
            &mut scene,
            json!({"list":list,"action":"remove","id":gone.uuid.to_string()}),
        )
        .unwrap();
    }
    let view = roster(
        &mut scene,
        json!({"list":"ip_bans","action":"remove","ip":"192.0.2.7"}),
    )
    .unwrap();
    for list in ["whitelist", "operators", "bans", "ipBans"] {
        assert_eq!(view[list], json!([]), "{list}");
    }
    let changes = scene.region.admin_changes;
    assert!(changes.ops && changes.whitelist && changes.player_bans && changes.ip_bans);
}

/// 加不了的人要说出来，名单不动；已有的管理员不改等级；过期的封禁不列。
///
/// Someone who cannot be added is an error and changes nothing, an existing operator keeps the
/// level, and expired bans are not listed.
#[test]
fn unknown_names_are_errors_and_existing_operators_keep_their_level() {
    let mut scene = scene(&[("Alex", 0)]);
    let alex = scene.region.players[&scene.id(0)].uuid;
    let add = |list: &str, name: &str, proxied: bool| json!({"list":list,"action":"add","name":name,"proxied":proxied});
    for name in ["", "two words", "line\nbreak", "名字", "seventeen_letters"] {
        let error = roster(&mut scene, add("bans", name, false)).unwrap_err();
        assert!(error.contains("1–16"), "{name}: {error}");
    }
    let error = roster(&mut scene, add("allowlist", "Notch", true)).unwrap_err();
    assert!(error.contains("代理转发"), "{error}");
    scene.region.online_mode = true;
    let error = roster(&mut scene, add("operators", "Notch", false)).unwrap_err();
    assert!(error.contains("找不到叫「Notch」"), "{error}");
    assert!(
        roster(
            &mut scene,
            json!({"list":"ops","action":"add","name":"Alex"})
        )
        .is_err()
    );
    assert_eq!(scene.region.admin_changes, Default::default());

    let known = NameAndId {
        uuid: Uuid::from_u128(9),
        name: "Known".into(),
    };
    scene.global.admin.remember_player(&known);
    let view = roster(&mut scene, add("allowlist", "known", true)).unwrap();
    assert_eq!(names(&view, "whitelist"), ["Known"]);

    let helper = NameAndId {
        uuid: alex,
        name: "Alex".into(),
    };
    scene.global.admin.op_player(helper, 2);
    let view = roster(&mut scene, add("operators", "Alex", false)).unwrap();
    assert_eq!(view["operators"][0]["level"], 2);

    let expired = crate::admin::BanListEntry {
        name: "Late".into(),
        entry: crate::admin::BanEntry {
            created: String::new(),
            source: "Server".into(),
            expires: Some(String::new()),
            expires_millis: Some(1),
            reason: None,
        },
    };
    scene.global.admin.ban_player(Uuid::from_u128(3), expired);
    assert_eq!(roster(&mut scene, Value::Null).unwrap()["bans"], json!([]));
}
