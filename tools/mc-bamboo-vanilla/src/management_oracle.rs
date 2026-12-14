//! 管理协议逐字段对拍。 / Field-by-field management protocol comparison.

use mc_bamboo_game::management::Sample;
use mc_bamboo_server::config_files;
use serde_json::{Value, json};
use std::{collections::BTreeSet, fs, path::Path};

const SOURCE: &str = "tools/mc-bamboo-vanilla/java/ManagementOracle.java";

fn request(method: &str, arg: Option<Value>) -> Value {
    let mut v = json!({"jsonrpc":"2.0","method":format!("minecraft:{method}")});
    if let Some(arg) = arg {
        v["params"] = json!([arg]);
    }
    v
}

fn cases() -> Vec<Value> {
    let mut cases = vec![json!({"jsonrpc":"2.0","method":"rpc.discover"})];
    cases.push(request("server/status", None));
    for event in [
        "started",
        "activity",
        "upgrade_started",
        "upgrade_progress",
        "upgrade_finished",
        "upgrade_failed",
        "joined",
        "heartbeat",
    ] {
        cases.push(json!({"event":event}));
    }
    cases.extend([
        request("players", None),
        request("server/status", None),
        request(
            "players/kick",
            Some(json!([{"player":{"name":"Keeper"},"message":{"literal":"bye"}}])),
        ),
        json!({"event":"left"}),
        request("server/status", None),
    ]);
    for (name, entry) in [
        ("allowlist", json!({"name":"Alex"})),
        (
            "operators",
            json!({"player":{"name":"Alex"},"permissionLevel":3,"bypassesPlayerLimit":true}),
        ),
        (
            "bans",
            json!({"player":{"name":"Alex"},"expires":"2080-01-01T00:00:00Z","reason":"reason"}),
        ),
        ("ip_bans", json!({"ip":"203.0.113.4","reason":"reason"})),
    ] {
        let key = entry
            .get("ip")
            .cloned()
            .unwrap_or_else(|| json!({"name":"Alex"}));
        cases.extend([
            request(&format!("{name}/add"), Some(json!([entry]))),
            request(name, None),
            request(&format!("{name}/remove"), Some(json!([key]))),
            request(&format!("{name}/set"), Some(json!([entry]))),
            request(&format!("{name}/clear"), None),
        ]);
    }
    for (name, value) in [
        ("autosave", json!(false)),
        ("difficulty", json!("hard")),
        ("enforce_allowlist", json!(true)),
        ("use_allowlist", json!(true)),
        ("max_players", json!(7)),
        ("pause_when_empty_seconds", json!(7)),
        ("player_idle_timeout", json!(7)),
        ("allow_flight", json!(true)),
        ("motd", json!("hello")),
        ("spawn_protection_radius", json!(7)),
        ("force_game_mode", json!(true)),
        ("game_mode", json!("adventure")),
        ("view_distance", json!(7)),
        ("simulation_distance", json!(7)),
        ("accept_transfers", json!(true)),
        ("status_heartbeat_interval", json!(7)),
        ("operator_user_permission_level", json!(3)),
        ("hide_online_players", json!(true)),
        ("status_replies", json!(false)),
        ("entity_broadcast_range", json!(145)),
    ] {
        cases.push(request(&format!("serversettings/{name}/set"), Some(value)));
        cases.push(request(&format!("serversettings/{name}"), None));
    }
    cases.extend([
        request(
            "gamerules/update",
            Some(json!({"key":"minecraft:keep_inventory","value":true})),
        ),
        request(
            "gamerules/update",
            Some(json!({"key":"minecraft:random_tick_speed","value":5})),
        ),
        request("gamerules", None),
        request(
            "server/system_message",
            Some(json!({"overlay":false,"message":{"literal":"hello"}})),
        ),
        request("server/save", Some(json!(true))),
        json!({"event":"saving"}),
        json!({"event":"saved"}),
        request("server/stop", None),
        json!({"event":"stopping"}),
        request("missing", None),
        request("players", Some(json!(1))),
        request("server/save", None),
        json!({"jsonrpc":"2.0","method":"minecraft:server/save","params":{"flush":false}}),
        json!({"jsonrpc":"2.0","method":"minecraft:server/save","params":{"wrong":false}}),
    ]);
    for (name, value) in [
        ("difficulty", json!("extreme")),
        ("game_mode", json!("abc")),
        ("simulation_distance", json!(-1)),
        ("view_distance", json!(55)),
        ("max_players", json!(-1)),
        ("entity_broadcast_range", json!(2)),
        ("player_idle_timeout", json!(-5)),
        ("operator_user_permission_level", json!(8)),
        ("status_heartbeat_interval", json!(-2)),
        ("motd", json!(23)),
    ] {
        cases.push(request(&format!("serversettings/{name}/set"), Some(value)));
        cases.push(request(&format!("serversettings/{name}"), None));
    }
    for (key, value) in [
        ("test", json!(false)),
        ("random_tick_speed", json!(-2)),
        ("keep_inventory", json!(2)),
        ("keep_inventory", json!("false")),
        ("keep_inventory", json!(true)),
    ] {
        cases.push(request(
            "gamerules/update",
            Some(json!({"key":key,"value":value})),
        ));
    }
    cases.extend([
        request("allowlist/add", Some(json!([{"name":"Alex"}]))),
        request("allowlist/add", Some(json!([{"name":"Alex"}]))),
        request("allowlist/set", Some(json!([{"name":"Alex"}]))),
        request("allowlist/clear", None),
        request("operators/add", Some(json!([{"player":{"name":"Alex"}}]))),
        request(
            "operators/add",
            Some(json!([{"player":{"name":"Alex"},"permissionLevel":2}])),
        ),
        request(
            "operators/add",
            Some(json!([{"player":{},"permissionLevel":9}])),
        ),
        request(
            "operators/add",
            Some(json!([{"player":{"name":"Alex"},"permissionLevel":9}])),
        ),
        request("operators/clear", None),
        request("bans/add", Some(json!([{"player":{"name":"Alex"}}]))),
        request("bans/clear", None),
        request(
            "server/system_message",
            Some(json!({"message":{"literal":"Hi"}})),
        ),
        request("players/kick", Some(json!([{}]))),
    ]);
    for (id, case) in cases.iter_mut().enumerate() {
        if case.get("method").is_some() {
            case["id"] = json!(id);
        }
    }
    cases
}

fn read(file: &Path) -> Result<Value, String> {
    serde_json::from_slice(&fs::read(file).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

fn step(ready: bool, sample: &mut Sample, dir: &Path, input: &Value) -> Result<Value, String> {
    let mut row = json!({});
    if let Some(event) = input["event"].as_str() {
        sample.event(event)?;
    } else {
        let method = input["method"].as_str().unwrap();
        row["response"] = mc_bamboo_server::management_sample(ready, input, |name, arg| {
            sample.invoke(name, &arg)
        })
        .unwrap_or_default();
        if matches!(
            method.split('/').next(),
            Some(
                "minecraft:allowlist"
                    | "minecraft:operators"
                    | "minecraft:bans"
                    | "minecraft:ip_bans"
            )
        ) {
            mc_bamboo_server::lists_oracle::write(dir, &sample.lists());
            for file in [
                "whitelist.json",
                "ops.json",
                "banned-players.json",
                "banned-ips.json",
            ] {
                row["files"][file] = read(&dir.join(file))?;
            }
        }
        if method.starts_with("minecraft:serversettings/") {
            for (key, value) in sample.property_changes() {
                config_files::store_property(dir, key, &value).map_err(|e| e.to_string())?;
            }
            row["settings"] = json!(config_files::stored_settings(dir).map_err(|e| e.to_string())?);
        }
        if method.contains("gamerules") {
            row["rules"] = sample.rules();
        }
        if method.ends_with("server/save") {
            row["flushed"] = json!(sample.flushed());
        }
        if method.ends_with("server/stop") {
            row["stopped"] = json!(sample.stopped());
        }
    }
    row["notifications"] = json!(sample.notifications());
    Ok(row)
}

pub fn run(java: &str, broken: bool) -> Result<(), String> {
    let path = crate::workspace_root()
        .join("target/agent-tmp")
        .join(format!("management-{}", std::process::id()));
    let official = path.join("official");
    let bamboo = path.join("bamboo");
    for dir in [&official, &bamboo] {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::write(bamboo.join("server.properties"), "white-list=false\n").map_err(|e| e.to_string())?;
    config_files::load_or_create(&bamboo, true).map_err(|e| e.to_string())?;
    let script = cases();
    let input = path.join("script.json");
    fs::write(&input, json!(script).to_string()).map_err(|e| e.to_string())?;
    let result = path.join("official.json");
    let output = crate::official_program(java, SOURCE)?
        .arg(official)
        .arg(input)
        .arg(&result)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let expected = read(&result)?;
    let rows = expected.as_array().ok_or("expected row array")?;
    if rows.len() != script.len() {
        return Err("row count mismatch".into());
    }
    let mut sample = Sample::default();
    let mut methods = BTreeSet::new();
    let mut events = BTreeSet::new();
    let mut failures = 0;
    let mut file_checks = 0;
    let mut rule_checks = 0;
    let mut setting_checks = 0;
    let mut actual = Vec::new();
    let mut ready = false;
    for (input, want) in script.iter().zip(rows) {
        ready |= input["event"] == "started";
        let mut got = step(ready, &mut sample, &bamboo, input)?;
        if let Some(name) = input["method"].as_str()
            && want["response"].get("result").is_some()
        {
            methods.insert(name);
        }
        for packet in want["notifications"].as_array().unwrap() {
            events.insert(packet["method"].as_str().unwrap());
        }
        if let Some(files) = want["files"].as_object() {
            file_checks += files.len();
        }
        if let Some(values) = want["rules"].as_object() {
            rule_checks += values.len();
        }
        if let Some(values) = want["settings"].as_object() {
            setting_checks += values.len();
        }
        if broken {
            match input["method"].as_str() {
                Some("minecraft:serversettings/view_distance")
                    if got["response"]["result"] == 55 =>
                {
                    got["response"]["result"] = json!(32)
                }
                Some("minecraft:serversettings/max_players") if got["response"]["result"] == -1 => {
                    got["settings"]["max-players"] = json!("20");
                }
                Some("minecraft:server/status") if !ready => {
                    got["response"]["error"]["code"] = json!(-32602)
                }
                Some("rpc.discover") => {
                    got["response"]["result"]["methods"][0]["name"] = json!("changed")
                }
                Some("minecraft:players") => got["response"]["result"] = json!([]),
                Some("minecraft:allowlist/add") => got["files"]["whitelist.json"] = json!([]),
                Some("minecraft:gamerules") => got["rules"]["keep_inventory"] = json!("false"),
                _ if input["event"] == "joined" => got["notifications"] = json!([]),
                _ => (),
            }
        }
        if got != *want {
            failures += 1;
            eprintln!("mismatch {input}");
            for key in [
                "response",
                "notifications",
                "files",
                "settings",
                "rules",
                "flushed",
                "stopped",
            ] {
                if want[key] != got[key] {
                    eprintln!(
                        "  {key}: official {:.220}, bamboo {:.220}",
                        want[key].to_string(),
                        got[key].to_string()
                    );
                }
            }
        }
        actual.push(got);
    }
    fs::write(path.join("bamboo.json"), json!(actual).to_string()).map_err(|e| e.to_string())?;
    for entry in rows[0]["response"]["result"]["methods"]
        .as_array()
        .ok_or("missing discovery")?
    {
        let name = entry["name"].as_str().unwrap();
        if !methods.contains(name) && !events.contains(name) {
            return Err(format!("uncovered method {name}"));
        }
    }
    println!(
        "management-oracle: {} cases, rpc.discover + {} methods, {} notifications, {file_checks} list files, {rule_checks} rule values, {setting_checks} settings, {failures} mismatches",
        script.len(),
        methods.len() - 1,
        events.len()
    );
    if failures != 0 {
        return Err(format!("mismatches saved in {}", path.display()));
    }
    Ok(())
}
