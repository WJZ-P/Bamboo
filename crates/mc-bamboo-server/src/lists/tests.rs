//! 名单文件的读写格式，全部落在临时目录里。

use super::*;
use crate::test_log::captured;
use mc_bamboo_game::admin::{AdminChanges, ban_date};
use uuid::Uuid;

const STEVE: &str = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
const ALEX: &str = "853c80ef-3c37-49fd-aa49-938b674adae6";

fn temp_dir() -> PathBuf {
    let path = std::env::temp_dir().join(format!("bamboo-lists-{}", Uuid::new_v4()));
    fs::create_dir_all(&path).expect("临时目录应该能建");
    path
}

struct Cleanup(PathBuf);

impl Drop for Cleanup {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn missing_files_are_empty_lists() {
    let dir = temp_dir();
    let _cleanup = Cleanup(dir.clone());
    assert_eq!(ListDirectory::at(&dir).load(), AdminSnapshot::default());
}

#[test]
fn startup_reads_all_four_official_formats() {
    let dir = temp_dir();
    let _cleanup = Cleanup(dir.clone());
    fs::write(
        dir.join(OPS_FILE),
        format!(r#"[{{"uuid":"{STEVE}","name":"Steve","level":4,"bypassesPlayerLimit":true}}]"#),
    )
    .unwrap();
    fs::write(
        dir.join(PLAYER_BANS_FILE),
        format!(
            r#"[{{"uuid":"{ALEX}","name":"Alex","created":"2026-09-15 11:20:48 +0000","source":"Steve","expires":"forever","reason":"spam"}}]"#
        ),
    )
    .unwrap();
    fs::write(
        dir.join(IP_BANS_FILE),
        r#"[{"ip":"127.0.0.1","created":"2026-09-15 11:20:48 +0000","source":"(Unknown)","expires":"forever","reason":null}]"#,
    )
    .unwrap();
    fs::write(
        dir.join(WHITELIST_FILE),
        format!(r#"[{{"uuid":"{STEVE}","name":"Steve"}}]"#),
    )
    .unwrap();

    let snapshot = ListDirectory::at(&dir).load();
    assert_eq!(
        snapshot.ops[&Uuid::parse_str(STEVE).unwrap()].entry.level,
        4
    );
    assert!(
        snapshot.ops[&Uuid::parse_str(STEVE).unwrap()]
            .entry
            .bypasses_player_limit
    );
    let alex = Uuid::parse_str(ALEX).unwrap();
    assert_eq!(snapshot.player_bans[&alex].entry.source, "Steve");
    assert_eq!(
        snapshot.player_bans[&alex].entry.reason.as_deref(),
        Some("spam")
    );
    assert_eq!(snapshot.player_bans[&alex].entry.expires, None);
    assert_eq!(snapshot.ip_bans["127.0.0.1"].entry.source, "(Unknown)");
    assert_eq!(
        snapshot.whitelist[&Uuid::parse_str(STEVE).unwrap()].name,
        "Steve"
    );
}

#[test]
fn writing_ops_uses_the_official_field_order() {
    let dir = temp_dir();
    let _cleanup = Cleanup(dir.clone());
    let mut snapshot = AdminSnapshot::default();
    let uuid = Uuid::parse_str(STEVE).unwrap();
    snapshot.ops.insert(
        uuid,
        OpListEntry {
            name: "Steve".to_owned(),
            entry: mc_bamboo_game::admin::OpEntry {
                level: 4,
                bypasses_player_limit: false,
            },
        },
    );
    let lists = ListDirectory::at(&dir);
    lists.save(
        &snapshot,
        AdminChanges {
            ops: true,
            ..Default::default()
        },
    );
    let text = fs::read_to_string(dir.join(OPS_FILE)).unwrap();
    assert_eq!(
        text,
        format!(
            "[\n  {{\n    \"uuid\": \"{STEVE}\",\n    \"name\": \"Steve\",\n    \"level\": 4,\n    \"bypassesPlayerLimit\": false\n  }}\n]"
        )
    );
    // 写回去还能读回来；读盘按文件顺序记下官方 `HashMap` 的顺序。
    snapshot.order.ops.insert(STEVE);
    assert_eq!(lists.load(), snapshot);
}

#[test]
fn banned_players_round_trip_with_forever_and_reason() {
    let dir = temp_dir();
    let _cleanup = Cleanup(dir.clone());
    let uuid = Uuid::parse_str(ALEX).unwrap();
    let mut snapshot = AdminSnapshot::default();
    snapshot.player_bans.insert(
        uuid,
        BanListEntry {
            name: "Alex".to_owned(),
            entry: BanEntry {
                created: ban_date(parse_ban_date("2026-09-15 11:20:48 +0000").unwrap()),
                source: "Steve".to_owned(),
                expires: None,
                expires_millis: None,
                reason: Some("spam".to_owned()),
            },
        },
    );
    let lists = ListDirectory::at(&dir);
    lists.save(
        &snapshot,
        AdminChanges {
            player_bans: true,
            ..Default::default()
        },
    );
    let text = fs::read_to_string(dir.join(PLAYER_BANS_FILE)).unwrap();
    assert!(text.contains("\"expires\": \"forever\""));
    assert!(text.contains("\"reason\": \"spam\""));
    assert_eq!(lists.load().player_bans, snapshot.player_bans);
}

#[test]
fn ban_dates_parse_and_format_like_the_official_pattern() {
    let text = "2026-09-15 11:20:48 +0000";
    let millis = parse_ban_date(text).expect("官方日期格式应该能解析");
    assert_eq!(parse_ban_date(&ban_date(millis)), Some(millis));
    assert_eq!(
        ban_date(millis),
        chrono::DateTime::from_timestamp_millis(millis)
            .unwrap()
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M:%S %z")
            .to_string()
    );
    assert_eq!(parse_ban_date("forever"), None);
    assert_eq!(
        parse_ban_date("2026-09-15 11:20:48 -0500"),
        Some(millis + 5 * 3_600_000)
    );
}

/// `usercache.json` 照官方 `CachedUserNameToIdResolver.save`：紧凑 JSON、`uuid` / `name` /
/// `expiresOn` 的顺序、没有换行；读回时不是对象、缺字段或日期坏的条目跳过。
///
/// `usercache.json` follows vanilla `CachedUserNameToIdResolver.save`: compact JSON, `uuid` /
/// `name` / `expiresOn` order, no newline; reading skips non-objects, missing fields and bad
/// dates.
#[test]
fn user_cache_uses_the_official_compact_format() {
    let dir = temp_dir();
    let _cleanup = Cleanup(dir.clone());
    let lists = ListDirectory::at(&dir);
    assert!(lists.load_user_cache().is_empty());
    let steve = UserCacheEntry {
        player: NameAndId {
            uuid: Uuid::parse_str(STEVE).unwrap(),
            name: "Steve".to_owned(),
        },
        expires: 1_700_000_000_000,
    };
    let alex = UserCacheEntry {
        player: NameAndId {
            uuid: Uuid::parse_str(ALEX).unwrap(),
            name: "Alex".to_owned(),
        },
        expires: 1_600_000_000_000,
    };
    lists.save_user_cache(&[steve.clone(), alex.clone()]);
    let text = fs::read_to_string(dir.join(USER_CACHE_FILE)).unwrap();
    assert_eq!(
        text,
        format!(
            "[{{\"uuid\":\"{STEVE}\",\"name\":\"Steve\",\"expiresOn\":\"{}\"}},\
             {{\"uuid\":\"{ALEX}\",\"name\":\"Alex\",\"expiresOn\":\"{}\"}}]",
            ban_date(steve.expires),
            ban_date(alex.expires)
        )
    );
    assert_eq!(lists.load_user_cache(), vec![steve.clone(), alex]);

    fs::write(
        dir.join(USER_CACHE_FILE),
        format!(
            "[1, {{\"uuid\":\"{STEVE}\",\"name\":\"Steve\",\"expiresOn\":\"2023-11-14 22:13:20 +0000\"}},\
             {{\"uuid\":\"{ALEX}\",\"name\":\"Alex\"}},\
             {{\"uuid\":\"{ALEX}\",\"name\":\"Alex\",\"expiresOn\":\"soon\"}}]"
        ),
    )
    .unwrap();
    assert_eq!(lists.load_user_cache(), vec![steve]);
    fs::write(dir.join(USER_CACHE_FILE), "{}").unwrap();
    assert!(lists.load_user_cache().is_empty());
}

/// 嵌入用法的空目录不读写 `usercache.json`：进服时不会在进程的当前目录里留下文件。
///
/// The embedded setup's empty directory neither reads nor writes `usercache.json`: joining
/// leaves no file in the process's working directory.
#[test]
fn an_empty_list_directory_keeps_the_user_cache_in_memory() {
    let lists = ListDirectory::at(PathBuf::new());
    let existed = Path::new(USER_CACHE_FILE).exists();
    lists.save_user_cache(&[UserCacheEntry {
        player: NameAndId {
            uuid: Uuid::parse_str(STEVE).unwrap(),
            name: "Steve".to_owned(),
        },
        expires: 1_700_000_000_000,
    }]);
    let created = !existed && Path::new(USER_CACHE_FILE).exists();
    if created {
        let _ = fs::remove_file(USER_CACHE_FILE);
    }
    assert!(!created, "空目录把 usercache.json 写进了当前目录");
    if !existed {
        assert!(lists.load_user_cache().is_empty());
    }
}

/// 没有原因的封禁不写 `reason`（官方 Gson 不写 null，写了 `null` 官方反而读不回来）；字符串照
/// Gson 的 HTML 安全转义；文件末尾没有换行。
///
/// A ban without a reason has no `reason` key (vanilla's Gson skips nulls, and a written `null`
/// would not load in vanilla); strings use Gson's HTML-safe escaping; no trailing newline.
#[test]
fn ip_bans_skip_a_missing_reason_and_escape_like_gson() {
    let dir = temp_dir();
    let _cleanup = Cleanup(dir.clone());
    let mut state = mc_bamboo_game::admin::AdminState::default();
    for (ip, reason) in [
        ("10.0.0.1", None),
        ("10.0.0.2", Some("<a & 'b'>=\u{2028}\u{1}")),
    ] {
        state.ban_ip(
            ip.to_owned(),
            BanListEntry {
                name: ip.to_owned(),
                entry: BanEntry {
                    created: ban_date(parse_ban_date("2026-09-15 11:20:48 +0000").unwrap()),
                    source: "Server".to_owned(),
                    expires: None,
                    expires_millis: None,
                    reason: reason.map(str::to_owned),
                },
            },
        );
    }
    let lists = ListDirectory::at(&dir);
    lists.save(
        &state.snapshot(),
        AdminChanges {
            ip_bans: true,
            ..Default::default()
        },
    );
    let text = fs::read_to_string(dir.join(IP_BANS_FILE)).unwrap();
    assert!(!text.ends_with('\n'));
    assert_eq!(text.matches("\"reason\"").count(), 1);
    assert!(text.contains(r#""reason": "\u003ca \u0026 \u0027b\u0027\u003e\u003d\u2028\u0001""#));
    assert_eq!(lists.load().ip_bans, state.ip_bans);
}

#[cfg(unix)]
#[test]
fn ban_dates_follow_local_winter_and_summer_offsets() {
    if std::env::var_os("BAMBOO_TEST_BAN_ZONE").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .env("TZ", "America/New_York")
            .env("BAMBOO_TEST_BAN_ZONE", "1")
            .arg("--exact")
            .arg("lists::tests::ban_dates_follow_local_winter_and_summer_offsets")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let dir = temp_dir();
    let _cleanup = Cleanup(dir.clone());
    let lists = ListDirectory::at(&dir);
    fs::write(dir.join(IP_BANS_FILE), r#"[{"ip":"127.0.0.1","created":"2026-01-01 01:02:03 +0000","expires":"2026-09-15 11:20:48 +0000"}]"#).unwrap();
    let snapshot = lists.load();
    let entry = &snapshot.ip_bans["127.0.0.1"].entry;
    assert_eq!(entry.created, "2025-12-31 20:02:03 -0500");
    assert_eq!(entry.expires.as_deref(), Some("2026-09-15 07:20:48 -0400"));
    assert_eq!(
        entry.expires_millis,
        parse_ban_date("2026-09-15 11:20:48 +0000")
    );
    lists.save(
        &snapshot,
        AdminChanges {
            ip_bans: true,
            ..Default::default()
        },
    );
    let data: Value = serde_json::from_slice(&fs::read(dir.join(IP_BANS_FILE)).unwrap()).unwrap();
    assert_eq!(data[0]["created"], "2025-12-31 20:02:03 -0500");
    assert_eq!(data[0]["expires"], "2026-09-15 07:20:48 -0400");
}

/// 名单写坏后第一次改动会重写整份：先把坏的那份留成副本，并说清。
///
/// The first change after a list is damaged rewrites the whole file: the damaged one is kept as
/// a copy first, and the log says so.
#[test]
fn a_damaged_list_is_copied_before_it_is_rewritten() {
    let all = AdminChanges {
        ops: true,
        player_bans: true,
        ip_bans: true,
        whitelist: true,
        ..AdminChanges::default()
    };
    let steve = format!(r#"{{"uuid":"{STEVE}","name":"Steve"}}"#);
    for (name, text, problem) in [
        (OPS_FILE, format!("[{steve},]"), "line 1 column"),
        (
            OPS_FILE,
            format!(r#"[{{"uuid":"{STEVE}","name":"Steve","level":"four"}}]"#),
            "level",
        ),
        (PLAYER_BANS_FILE, format!("[{steve}"), "line 1 column"),
        (
            IP_BANS_FILE,
            r#"[{"ip":"1.2.3.4"},{"address":"5.6.7.8"}]"#.to_owned(),
            "entry 2 does not have an ip",
        ),
        (
            WHITELIST_FILE,
            format!(r#"[{steve},{{"name":"Alex"}}]"#),
            "entry 2 does not have a valid uuid",
        ),
    ] {
        let dir = temp_dir();
        let _cleanup = Cleanup(dir.clone());
        let file = dir.join(name);
        fs::write(&file, &text).unwrap();
        let lists = ListDirectory::at(&dir);
        let (snapshot, log) = captured(|| lists.load());
        assert!(
            log.contains(problem) && log.contains(file.to_str().unwrap()),
            "{log}"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), text, "读不改文件");

        let ((), log) = captured(|| lists.save(&snapshot, all));
        let copy = dir.join(format!("{name}.broken"));
        assert_eq!(fs::read_to_string(&copy).unwrap(), text);
        assert!(log.contains(copy.to_str().unwrap()), "{log}");
        assert!(serde_json::from_str::<Vec<Value>>(&fs::read_to_string(&file).unwrap()).is_ok());

        // 改好的文件不再留副本；再坏一次、内容不同的另存一份。
        // A good file leaves no copy; a different damaged one gets its own.
        let ((), log) = captured(|| lists.save(&snapshot, all));
        assert!(log.is_empty(), "{log}");
        fs::write(&file, "[oops").unwrap();
        lists.save(&snapshot, all);
        assert_eq!(fs::read_to_string(&copy).unwrap(), text);
        assert_eq!(
            fs::read_to_string(dir.join(format!("{name}.broken-2"))).unwrap(),
            "[oops"
        );
    }
}

/// 读不出来的名单不能盖掉。 / A list that cannot be read must not be overwritten.
#[cfg(unix)]
#[test]
fn an_unreadable_list_is_not_overwritten() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir();
    let _cleanup = Cleanup(dir.clone());
    let file = dir.join(WHITELIST_FILE);
    let text = format!(r#"[{{"uuid":"{STEVE}","name":"Steve"}}]"#);
    fs::write(&file, &text).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o0)).unwrap();
    // root 不受权限限制。 / Permissions do not bind root.
    if fs::read(&file).is_ok() {
        return;
    }
    let lists = ListDirectory::at(&dir);
    assert!(!whitelist_is_empty(&dir));
    let ((), log) = captured(|| {
        let snapshot = lists.load();
        lists.save(
            &snapshot,
            AdminChanges {
                whitelist: true,
                ..AdminChanges::default()
            },
        );
    });
    assert!(log.contains("ERROR") && log.contains("not saved"), "{log}");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read_to_string(&file).unwrap(), text);
}

/// 记事本存的开头带 BOM，官方（Gson）读得进去。 / Notepad's leading BOM is fine for Gson.
#[test]
fn a_byte_order_mark_does_not_damage_a_list() {
    let dir = temp_dir();
    let _cleanup = Cleanup(dir.clone());
    let text = format!("\u{feff}[{{\"uuid\":\"{STEVE}\",\"name\":\"Steve\"}}]");
    fs::write(dir.join(WHITELIST_FILE), text).unwrap();
    let (snapshot, log) = captured(|| ListDirectory::at(&dir).load());
    assert_eq!(snapshot.whitelist.len(), 1);
    assert!(log.is_empty(), "{log}");
}

/// 老目录里空白名单会让 `white-list` 自动关掉一次；写坏的白名单不算空，不能把人都放进来。
///
/// An empty whitelist switches `white-list` off once in old directories. A damaged one is not
/// empty and must not let everyone in.
#[test]
fn a_damaged_whitelist_does_not_switch_the_whitelist_off() {
    use crate::config_files::{BAMBOO_FILE, PROPERTIES_FILE, load_or_create};
    for (whitelist, on) in [("[]", false), ("[{", true)] {
        let dir = temp_dir();
        let _cleanup = Cleanup(dir.clone());
        fs::write(dir.join(PROPERTIES_FILE), "white-list=true\n").unwrap();
        fs::write(dir.join(BAMBOO_FILE), "").unwrap();
        fs::write(dir.join(WHITELIST_FILE), whitelist).unwrap();
        let files = load_or_create(&dir, true).unwrap();
        assert_eq!(files.official.white_list, on, "{whitelist}");
    }
}
