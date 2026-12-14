//! 管理名单文件（`ops.json`、`banned-players.json`、`banned-ips.json`、`whitelist.json`）
//! 和官方 `StoredUserList` 对拍。
//!
//! 同一份操作脚本两边各跑一遍：Bamboo 改世界线程里的 `AdminState`，再用连接层的写法写出四份
//! 文件；官方用 `UserBanList` 等在临时目录里加删条目。四份文件逐字节比较，条目的先后要跟着
//! 官方 `HashMap` 的遍历顺序（桶数组会长大、删了不缩、`reload` 先清空再放回）。然后官方读
//! Bamboo 的文件再存一遍，Bamboo 也读自己的文件再存一遍，两边还要一样。
//!
//! Admin list files compared with vanilla `StoredUserList`.
//!
//! One operation script runs on both sides: Bamboo changes the world thread's `AdminState` and
//! writes the four files the way the connection layer does; vanilla adds and removes entries
//! with `UserBanList` and friends in a scratch directory. The four files are compared byte for
//! byte, so the entry order has to follow vanilla's `HashMap` iteration (the bucket array grows,
//! never shrinks on removal, and `reload` clears then refills). Then vanilla loads Bamboo's files
//! and saves them again, Bamboo does the same with its own, and the results must match.

use std::{fmt::Write as _, fs, path::Path};

use mc_bamboo_game::admin::{AdminState, BanEntry, BanListEntry, NameAndId, OpEntry, OpListEntry};
use uuid::Uuid;

const SOURCE: &str = "tools/mc-bamboo-vanilla/java/AdminListsOracle.java";
const FILES: [&str; 4] = [
    "banned-players.json",
    "banned-ips.json",
    "ops.json",
    "whitelist.json",
];

/// 一个玩家：名字和一个散开的 UUID（不同的 UUID 文本落进不同的桶）。
///
/// A player: a name and a spread-out UUID (different UUID texts land in different buckets).
fn player(kind: u8, index: u32) -> (Uuid, String) {
    let seed = u128::from(kind) << 120 | u128::from(index).wrapping_mul(0x9e37_79b9_7f4a_7c15_f39c);
    let uuid = uuid::Builder::from_u128(seed.wrapping_mul(0x2545_f491_4f6c_dd1d))
        .with_version(uuid::Version::Md5)
        .with_variant(uuid::Variant::RFC4122)
        .into_uuid();
    (uuid, format!("P{kind}x{index}"))
}

/// 脚本：一行一步，字段用制表符分开，两边按同样的意思执行。
///
/// The script: one step per line, tab-separated fields, read the same way on both sides.
fn script() -> Vec<Vec<String>> {
    let created = "2026-09-15 11:20:48 +0000";
    let later = "2027-01-02 03:04:05 +0000";
    let mut steps: Vec<Vec<String>> = Vec::new();
    let mut push = |fields: &[&str]| steps.push(fields.iter().map(|f| (*f).to_owned()).collect());
    // 玩家封禁：长到 20 个（桶数组 16 → 32），解封 15 个，再加 3 个。
    for index in 0..20 {
        let (uuid, name) = player(1, index);
        // Gson 默认 `htmlSafe`：`<`、`>`、`&`、`=`、`'` 要转义成 `\u003c` 这类。
        let reason = match index % 3 {
            0 => "spam",
            1 => "<b>a & b = 'c'</b> \u{2028}\u{1}\"é\\",
            _ => "-",
        };
        let expires = if index % 4 == 0 { later } else { "forever" };
        push(&[
            "ban",
            &uuid.to_string(),
            &name,
            created,
            "Server",
            expires,
            reason,
        ]);
    }
    for index in 0..15 {
        let (uuid, _) = player(1, index);
        push(&["pardon", &uuid.to_string()]);
    }
    for index in 20..23 {
        let (uuid, name) = player(1, index);
        push(&[
            "ban",
            &uuid.to_string(),
            &name,
            created,
            "Kitten",
            "forever",
            "-",
        ]);
    }
    // IP 封禁。
    for ip in [
        "10.0.0.1",
        "127.0.0.1",
        "192.168.1.20",
        "203.0.113.9",
        "::1",
        "2001:db8::7",
    ] {
        push(&["banip", ip, created, "Server", "forever", "why"]);
    }
    push(&["pardonip", "127.0.0.1"]);
    push(&["pardonip", "::1"]);
    // OP：等级 1 到 4、一个能越过人数上限；撤掉一个，再把一个已有的改等级（位置不动）。
    for index in 0..5 {
        let (uuid, name) = player(2, index);
        let level = (index % 4 + 1).to_string();
        let bypass = if index == 2 { "true" } else { "false" };
        push(&["op", &uuid.to_string(), &name, &level, bypass]);
    }
    let (deopped, _) = player(2, 1);
    push(&["deop", &deopped.to_string()]);
    let (reopped, name) = player(2, 3);
    push(&["op", &reopped.to_string(), &name, "2", "false"]);
    // 白名单：长到 14 个（16 → 32），移出 6 个，`reload` 之后再加 2 个。
    for index in 0..14 {
        let (uuid, name) = player(3, index);
        push(&["whitelist", &uuid.to_string(), &name]);
    }
    for index in [0, 2, 4, 6, 8, 10] {
        let (uuid, _) = player(3, index);
        push(&["unwhitelist", &uuid.to_string()]);
    }
    push(&["reloadwhitelist"]);
    for index in 14..16 {
        let (uuid, name) = player(3, index);
        push(&["whitelist", &uuid.to_string(), &name]);
    }
    steps
}

fn ban(name: &str, created: &str, source: &str, expires: &str, reason: &str) -> BanListEntry {
    BanListEntry {
        name: name.to_owned(),
        entry: BanEntry {
            created: created.to_owned(),
            source: source.to_owned(),
            expires: (expires != "forever").then(|| expires.to_owned()),
            expires_millis: mc_bamboo_game::admin::parse_ban_date(expires),
            reason: (reason != "-").then(|| reason.to_owned()),
        },
    }
}

fn uuid(text: &str) -> Result<Uuid, String> {
    Uuid::parse_str(text).map_err(|error| format!("bad uuid {text}: {error}"))
}

/// Bamboo 这边照脚本改 `AdminState`。
///
/// Bamboo applies the script to an `AdminState`.
fn apply(state: &mut AdminState, steps: &[Vec<String>]) -> Result<(), String> {
    for fields in steps {
        let field = |index: usize| fields.get(index).map(String::as_str).unwrap_or_default();
        match field(0) {
            "ban" => state.ban_player(
                uuid(field(1))?,
                ban(field(2), field(3), field(4), field(5), field(6)),
            ),
            "pardon" => {
                state.pardon_player(uuid(field(1))?);
            }
            "banip" => state.ban_ip(
                field(1).to_owned(),
                ban(field(1), field(2), field(3), field(4), field(5)),
            ),
            "pardonip" => {
                state.pardon_ip(field(1));
            }
            "op" => {
                let id = uuid(field(1))?;
                state.order.ops.insert(&id.to_string());
                state.ops.insert(
                    id,
                    OpListEntry {
                        name: field(2).to_owned(),
                        entry: OpEntry {
                            level: field(3).parse().map_err(|_| "bad level".to_owned())?,
                            bypasses_player_limit: field(4) == "true",
                        },
                    },
                );
            }
            "deop" => {
                state.deop_player(uuid(field(1))?);
            }
            "whitelist" => state.whitelist_player(NameAndId {
                uuid: uuid(field(1))?,
                name: field(2).to_owned(),
            }),
            "unwhitelist" => {
                state.unwhitelist_player(uuid(field(1))?);
            }
            "reloadwhitelist" => {
                // 官方读的是上一次 `save` 写下的文件，也就是现在的遍历顺序。
                // Vanilla reads the file the last `save` wrote, i.e. the current order.
                let entries: Vec<NameAndId> = state
                    .order
                    .whitelist(&state.whitelist)
                    .into_iter()
                    .map(|(_, entry)| entry.clone())
                    .collect();
                state.reload_whitelist(entries);
            }
            other => return Err(format!("unknown step {other}")),
        }
    }
    Ok(())
}

fn compare_dirs(what: &str, ours: &Path, theirs: &Path) -> Result<(), String> {
    for name in FILES {
        let read = |dir: &Path| {
            fs::read_to_string(dir.join(name)).map_err(|error| {
                format!("{what}: cannot read {}: {error}", dir.join(name).display())
            })
        };
        let (bamboo, official) = (read(ours)?, read(theirs)?);
        if bamboo != official {
            return Err(format!(
                "{what}: {name} differs\n--- bamboo\n{bamboo}\n--- official\n{official}"
            ));
        }
    }
    Ok(())
}

/// 跑对拍。 / Run the comparison.
pub fn run(java: &str) -> Result<(), String> {
    let dir = crate::workspace_root().join("target/vanilla/admin-lists-check");
    let _ = fs::remove_dir_all(&dir);
    let (bamboo, official, reloaded, bamboo_reloaded) = (
        dir.join("bamboo"),
        dir.join("official"),
        dir.join("official-reloaded"),
        dir.join("bamboo-reloaded"),
    );
    for path in [&bamboo, &bamboo_reloaded] {
        fs::create_dir_all(path)
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
    }
    let steps = script();
    let mut text = String::new();
    for fields in &steps {
        let _ = writeln!(text, "{}", fields.join("\t"));
    }
    let script_path = dir.join("script.tsv");
    fs::write(&script_path, text).map_err(|error| format!("cannot write the script: {error}"))?;

    let mut state = AdminState::default();
    apply(&mut state, &steps)?;
    mc_bamboo_server::lists_oracle::write(&bamboo, &state.snapshot());
    let snapshot = mc_bamboo_server::lists_oracle::read(&bamboo);
    mc_bamboo_server::lists_oracle::write(&bamboo_reloaded, &snapshot);

    let output = crate::official_program(java, SOURCE)?
        .arg(&script_path)
        .arg(&official)
        .arg(&bamboo)
        .arg(&reloaded)
        .output()
        .map_err(|error| format!("cannot run the official list oracle: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "official list oracle failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    compare_dirs("after the script", &bamboo, &official)?;
    compare_dirs("after a reload", &bamboo_reloaded, &reloaded)?;
    let _ = fs::remove_dir_all(&dir);
    println!(
        "admin-lists: {} steps; ops.json, banned-players.json, banned-ips.json and whitelist.json match the official StoredUserList after the script and after a reload",
        steps.len()
    );
    Ok(())
}
