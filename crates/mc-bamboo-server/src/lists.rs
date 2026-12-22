//! 工作目录里的四份管理名单：`ops.json`、`banned-players.json`、
//! `banned-ips.json`、`whitelist.json`，以及档案缓存 `usercache.json`。
//!
//! 启动时同步读一次（和官方 `StoredUserList.load` 一样），之后世界线程把变更
//! 发布回来，由连接层这侧的任务写盘，世界线程不做 IO。
//! 文件格式照官方 `StoredUserList.save`：pretty-printed JSON 数组，字段顺序和
//! 官方 `serialize` 一致。写盘先写临时文件再 rename，同一个文件按顺序写。
//!
//! 文件写坏了照官方当成空名单（或跳过坏的那几条），下一次改名单会按内存里的重写整份，手写的
//! 内容就没了；所以重写之前先把读不全的文件另存一份 `<文件名>.broken`。
//!
//! The four admin lists in the working directory. They are read once at startup and
//! written back from the connection side whenever the world thread publishes a change.
//!
//! A damaged file counts as an empty list (or loses the bad entries), like vanilla, and the next
//! change rewrites it from memory. So a file that could not be read in full is first copied to
//! `<name>.broken`.

use std::{
    collections::BTreeMap,
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
};

use mc_bamboo_game::admin::{
    AdminChanges, AdminSnapshot, BanEntry, BanListEntry, HashOrder, ListOrder, NameAndId,
    OpListEntry, UserCacheEntry, ban_date, parse_ban_date,
};
use mc_bamboo_storage::world_dir::replace_user_file;
use serde_json::{Map, Value};
use tracing::{error, warn};
use uuid::Uuid;

pub(crate) use crate::ops::OPS_FILE;
pub(crate) const PLAYER_BANS_FILE: &str = "banned-players.json";
pub(crate) const IP_BANS_FILE: &str = "banned-ips.json";
pub(crate) const WHITELIST_FILE: &str = "whitelist.json";
pub(crate) const USER_CACHE_FILE: &str = "usercache.json";

/// 四份文件所在的目录。`Server` 启动时从这里读，写盘也写回这里。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ListDirectory(PathBuf);

impl ListDirectory {
    pub(crate) fn at(path: impl Into<PathBuf>) -> Self {
        Self(path.into())
    }

    /// 档案缓存每次进服都要写；嵌入用法（`ServerConfig::default()`，目录是空路径）没有服务器
    /// 目录，缓存只留在内存里，不落到进程的当前目录。
    ///
    /// The profile cache is written on every join; the embedded setup
    /// (`ServerConfig::default()`, an empty path) has no server directory, so the cache stays
    /// in memory instead of landing in the process's working directory.
    fn keeps_user_cache(&self) -> bool {
        !self.0.as_os_str().is_empty()
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// 启动时读完四份文件。缺文件当成空名单，坏文件警告后当成空名单。官方 `load` 把条目
    /// 按文件顺序放进新建的 `HashMap`，顺序跟着记下来（[`HashOrder`]）。
    ///
    /// Read all four files at start-up. A missing file is an empty list; a broken one warns
    /// and is empty. Vanilla `load` puts the entries into a fresh `HashMap` in file order, and
    /// that order is recorded too ([`HashOrder`]).
    pub(crate) fn load(&self) -> AdminSnapshot {
        let (ops, ops_order) = parse_ops(&self.read_list(OPS_FILE));
        let (player_bans, player_bans_order) =
            parse_player_bans(&array(&self.read_list(PLAYER_BANS_FILE)));
        let (ip_bans, ip_bans_order) = parse_ip_bans(&array(&self.read_list(IP_BANS_FILE)));
        let whitelist = self.load_whitelist();
        let whitelist_order = HashOrder::loaded(
            whitelist
                .iter()
                .map(|entry| entry.uuid.to_string())
                .collect::<Vec<_>>()
                .iter()
                .map(String::as_str),
        );
        AdminSnapshot {
            ops,
            player_bans,
            ip_bans,
            whitelist: whitelist
                .into_iter()
                .map(|entry| (entry.uuid, entry))
                .collect(),
            order: ListOrder {
                ops: ops_order,
                player_bans: player_bans_order,
                ip_bans: ip_bans_order,
                whitelist: whitelist_order,
            },
            using_whitelist: false,
        }
    }

    /// 只重读白名单，`/whitelist reload` 用；按文件顺序。
    ///
    /// Reread only the whitelist for `/whitelist reload`, in file order.
    pub(crate) fn load_whitelist(&self) -> Vec<NameAndId> {
        parse_whitelist(&array(&self.read_list(WHITELIST_FILE)))
    }

    /// 一份名单的文本，读不全时说清哪里坏了、会怎样。
    ///
    /// The text of one list; when not all of it can be used, say what is wrong and what follows.
    fn read_list(&self, name: &str) -> String {
        let path = self.file(name);
        let text = match read_text(&path) {
            Ok(text) => text,
            Err(error) => {
                warn!(%error, path = %path.display(), "could not read this list, so it counts as empty and changes to it are not saved. Fix the file or its permissions and restart");
                return String::new();
            }
        };
        if let Some(problem) = damage(name, &text) {
            warn!(problem, path = %path.display(), "this list is damaged: the server ignores the part it cannot read. The file has not been changed; fix it and restart. If the list is changed first, the damaged file is kept as a .broken copy");
        }
        text
    }

    /// 官方 `CachedUserNameToIdResolver.load`：不是 JSON 数组就整份当空；条目要是带
    /// `uuid`、`name`、`expiresOn` 的对象，日期解析不了的跳过。
    ///
    /// Vanilla `CachedUserNameToIdResolver.load`: anything but a JSON array counts as empty;
    /// entries must be objects with `uuid`, `name` and `expiresOn`, and an unparsable date
    /// skips the entry.
    pub(crate) fn load_user_cache(&self) -> Vec<UserCacheEntry> {
        if !self.keeps_user_cache() {
            return Vec::new();
        }
        let path = self.file(USER_CACHE_FILE);
        let text = read_text(&path).unwrap_or_else(|error| {
            warn!(%error, path = %path.display(), "could not read the profile cache");
            String::new()
        });
        array(&text)
            .iter()
            .filter_map(|value| {
                let object = value.as_object()?;
                let player = name_and_id(object)?;
                let date = primitive_string(object.get("expiresOn")?)?;
                let Some(expires) = parse_ban_date(&date) else {
                    warn!(date, "Failed to parse date in usercache.json");
                    return None;
                };
                Some(UserCacheEntry { player, expires })
            })
            .collect()
    }

    /// 官方 `CachedUserNameToIdResolver.save`：Gson 默认的紧凑 JSON，每条按 `uuid`、`name`、
    /// `expiresOn` 的顺序，不带换行。
    ///
    /// Vanilla `CachedUserNameToIdResolver.save`: Gson's default compact JSON, each entry
    /// `uuid`, `name`, `expiresOn` in that order, without a trailing newline.
    pub(crate) fn save_user_cache(&self, entries: &[UserCacheEntry]) {
        if !self.keeps_user_cache() {
            return;
        }
        let path = self.file(USER_CACHE_FILE);
        let value = Value::Array(
            entries
                .iter()
                .map(|entry| {
                    let mut object = Map::new();
                    object.insert(
                        "uuid".to_owned(),
                        Value::String(entry.player.uuid.to_string()),
                    );
                    object.insert("name".to_owned(), Value::String(entry.player.name.clone()));
                    object.insert(
                        "expiresOn".to_owned(),
                        Value::String(ban_date(entry.expires)),
                    );
                    Value::Object(object)
                })
                .collect(),
        );
        let text = match serde_json::to_string(&value) {
            Ok(text) => text,
            Err(error) => {
                warn!(%error, "could not serialize usercache.json");
                return;
            }
        };
        replace_file(&path, &text);
    }

    /// 把变了的文件写回。每个文件独立：一次改名失败不影响别的文件。
    pub(crate) fn save(&self, snapshot: &AdminSnapshot, changes: AdminChanges) {
        if changes.ops {
            self.save_list(OPS_FILE, &ops_json(snapshot));
        }
        if changes.player_bans {
            self.save_list(PLAYER_BANS_FILE, &player_bans_json(snapshot));
        }
        if changes.ip_bans {
            self.save_list(IP_BANS_FILE, &ip_bans_json(snapshot));
        }
        if changes.whitelist {
            self.save_list(WHITELIST_FILE, &whitelist_json(snapshot));
        }
    }

    /// 重写一份名单。原来的文件读不全时先留一份副本；留不下来就不写。
    ///
    /// Rewrite one list. A file that could not be read in full is copied first; when the copy
    /// fails nothing is written.
    fn save_list(&self, name: &str, value: &Value) {
        let path = self.file(name);
        match keep_damaged(&path, name) {
            Ok(None) => {}
            Ok(Some((copy, problem))) => {
                warn!(problem, path = %path.display(), copy = %copy.display(), "this list was damaged and is now rewritten; the damaged file is kept as a copy, add the missing entries back from there");
            }
            Err(error) => {
                error!(%error, path = %path.display(), "this change is not saved: the file on disk cannot be read or copied, and overwriting it would lose what it holds. Fix the file or its permissions");
                return;
            }
        }
        write_pretty(&path, value);
    }
}

/// 目录里的白名单是不是一个人都没有（含没有文件）。写坏的、读不了的不算空：老目录里空白名单
/// 会让 `white-list` 自动关掉，文件坏了不能放所有人进来。
///
/// Whether the directory's whitelist has no entries (or no file). A damaged or unreadable file
/// is not empty: an empty one switches `white-list` off in old directories, and a damaged file
/// must not let everyone in.
pub(crate) fn whitelist_is_empty(directory: &Path) -> bool {
    read_text(&directory.join(WHITELIST_FILE)).is_ok_and(|text| {
        damage(WHITELIST_FILE, &text).is_none() && parse_whitelist(&array(&text)).is_empty()
    })
}

/// 文件的文本，没有文件时是空的。开头的 BOM 去掉，和 Gson 的 `JsonReader` 一样。
///
/// The text of a file, empty when there is none. A leading byte order mark is dropped like
/// Gson's `JsonReader` does.
fn read_text(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(match text.strip_prefix('\u{feff}') {
            Some(rest) => rest.to_owned(),
            None => text,
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error),
    }
}

fn array(text: &str) -> Vec<Value> {
    serde_json::from_str(text).unwrap_or_default()
}

/// 名单里服务器读不进去的第一处；全读得进去时是 `None`。
///
/// The first thing in a list the server cannot read; `None` when it can use all of it.
fn damage(name: &str, text: &str) -> Option<String> {
    if text.trim().is_empty() {
        return None;
    }
    let entries: Vec<Value> = match serde_json::from_str(text) {
        Ok(entries) => entries,
        Err(error) => return Some(error.to_string()),
    };
    let known = |entry: &Value| {
        entry.as_object().is_some_and(|object| {
            if name == IP_BANS_FILE {
                object.get("ip").is_some_and(Value::is_string)
            } else {
                name_and_id(object).is_some()
            }
        })
    };
    if let Some(index) = entries.iter().position(|entry| !known(entry)) {
        let needs = if name == IP_BANS_FILE {
            "an ip"
        } else {
            "a valid uuid and a name"
        };
        return Some(format!("entry {} does not have {needs}", index + 1));
    }
    (name == OPS_FILE && crate::ops::Ops::parse(text).is_none())
        .then(|| "an entry has a level that is not a number".to_owned())
}

/// 磁盘上的名单读不全时复制成 `<文件名>.broken`（有了就 `.broken-2`、`.broken-3`），返回副本
/// 的位置和坏在哪里。同样内容的副本已经有了就用那一份。
///
/// Copy the list on disk to `<name>.broken` (then `.broken-2`, `.broken-3`) when not all of it
/// can be read, returning the copy and the problem. An identical earlier copy is reused.
fn keep_damaged(path: &Path, name: &str) -> io::Result<Option<(PathBuf, String)>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let problem = match std::str::from_utf8(&bytes) {
        Ok(text) => damage(name, text.strip_prefix('\u{feff}').unwrap_or(text)),
        Err(error) => Some(error.to_string()),
    };
    let Some(problem) = problem else {
        return Ok(None);
    };
    let mut number = 1;
    loop {
        let copy = path.with_file_name(match number {
            1 => format!("{name}.broken"),
            _ => format!("{name}.broken-{number}"),
        });
        match fs::read(&copy) {
            Ok(earlier) if earlier == bytes => return Ok(Some((copy, problem))),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                fs::copy(path, &copy)?;
                return Ok(Some((copy, problem)));
            }
            Ok(_) => number += 1,
            Err(error) => return Err(error),
        }
    }
}

/// 官方 `ServerOpListEntry(JsonObject)` 的解析。`ops.rs` 里的 `Ops::parse` 已经
/// 实现了 Gson 兼容的 `level` 规则和「整个文件作废」的判断，这里复用它，再补上
/// 写回文件要用的玩家名。
fn parse_ops(text: &str) -> (BTreeMap<Uuid, OpListEntry>, HashOrder) {
    let mut order = HashOrder::default();
    let Some(ops) = crate::ops::Ops::parse(text) else {
        return (BTreeMap::new(), order);
    };
    let mut entries = BTreeMap::new();
    let Ok(values) = serde_json::from_str::<Vec<Value>>(text) else {
        return (entries, order);
    };
    for value in &values {
        let Some(object) = value.as_object() else {
            continue;
        };
        let Some(player) = name_and_id(object) else {
            continue;
        };
        if let Some(op) = ops.get(player.uuid) {
            order.insert(&player.uuid.to_string());
            entries.insert(
                player.uuid,
                OpListEntry {
                    name: player.name,
                    entry: op,
                },
            );
        }
    }
    (entries, order)
}

/// Gson 的 `getAsString` 接受任何原始值。
fn primitive_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

/// 官方 `NameAndId.fromJson`。没有 `uuid`/`name` 或 UUID 写错时跳过这一条。
fn name_and_id(object: &Map<String, Value>) -> Option<NameAndId> {
    let uuid = Uuid::parse_str(object.get("uuid")?.as_str()?).ok()?;
    let name = primitive_string(object.get("name")?)?;
    Some(NameAndId { uuid, name })
}

fn parse_player_bans(entries: &[Value]) -> (BTreeMap<Uuid, BanListEntry>, HashOrder) {
    let mut bans = BTreeMap::new();
    let mut order = HashOrder::default();
    for entry in entries {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let Some(player) = name_and_id(object) else {
            continue;
        };
        order.insert(&player.uuid.to_string());
        bans.insert(
            player.uuid,
            BanListEntry {
                name: player.name,
                entry: ban_entry(object),
            },
        );
    }
    (bans, order)
}

fn parse_ip_bans(entries: &[Value]) -> (BTreeMap<String, BanListEntry>, HashOrder) {
    let mut bans = BTreeMap::new();
    let mut order = HashOrder::default();
    for entry in entries {
        let Some(object) = entry.as_object() else {
            continue;
        };
        let Some(ip) = object.get("ip").and_then(Value::as_str) else {
            continue;
        };
        order.insert(ip);
        bans.insert(
            ip.to_owned(),
            BanListEntry {
                name: ip.to_owned(),
                entry: ban_entry(object),
            },
        );
    }
    (bans, order)
}

/// 文件顺序的白名单条目。重复的 UUID 照 `HashMap.put`：值换成后面的，位置留在第一次。
///
/// Whitelist entries in file order. A repeated UUID follows `HashMap.put`: the later value
/// wins and the first position stays.
fn parse_whitelist(entries: &[Value]) -> Vec<NameAndId> {
    let mut list: Vec<NameAndId> = Vec::new();
    for entry in entries {
        if let Some(object) = entry.as_object()
            && let Some(player) = name_and_id(object)
        {
            match list.iter_mut().find(|known| known.uuid == player.uuid) {
                Some(known) => *known = player,
                None => list.push(player),
            }
        }
    }
    list
}

/// 官方 `BanListEntry(JsonObject)`。日期格式 `yyyy-MM-dd HH:mm:ss Z`。
fn ban_entry(object: &Map<String, Value>) -> BanEntry {
    let text = |key: &str| object.get(key).and_then(Value::as_str).map(str::to_owned);
    let created = ban_date(
        text("created")
            .as_deref()
            .and_then(parse_ban_date)
            .unwrap_or_else(mc_bamboo_game::admin::now_millis),
    );
    let source = text("source").unwrap_or_else(|| "(Unknown)".to_owned());
    let expires_millis = text("expires").as_deref().and_then(parse_ban_date);
    let expires = expires_millis.map(ban_date);
    BanEntry {
        created,
        source,
        expires,
        expires_millis,
        reason: text("reason"),
    }
}

/// 官方 `ServerOpListEntry.serialize` 的字段顺序，条目按官方 `HashMap` 的遍历顺序。
fn ops_json(snapshot: &AdminSnapshot) -> Value {
    Value::Array(
        snapshot
            .order
            .ops(&snapshot.ops)
            .into_iter()
            .map(|(uuid, op)| {
                let mut object = Map::new();
                object.insert("uuid".to_owned(), Value::String(uuid.to_string()));
                object.insert("name".to_owned(), Value::String(op.name.clone()));
                object.insert("level".to_owned(), Value::from(op.entry.level));
                object.insert(
                    "bypassesPlayerLimit".to_owned(),
                    Value::Bool(op.entry.bypasses_player_limit),
                );
                Value::Object(object)
            })
            .collect(),
    )
}

/// 官方 `BanListEntry.serialize` 的字段顺序，加上玩家名单的 `uuid`/`name`
/// 或 IP 名单的 `ip`。
fn ban_fields(ban: &BanListEntry, object: &mut Map<String, Value>) {
    object.insert(
        "created".to_owned(),
        Value::String(ban_date(
            parse_ban_date(&ban.entry.created).unwrap_or_else(mc_bamboo_game::admin::now_millis),
        )),
    );
    object.insert("source".to_owned(), Value::String(ban.entry.source.clone()));
    object.insert(
        "expires".to_owned(),
        Value::String(
            ban.entry
                .expires_millis
                .map(ban_date)
                .unwrap_or_else(|| "forever".to_owned()),
        ),
    );
    // 官方 `addProperty("reason", null)` 放进 `JsonNull`，而 `StoredUserList.GSON` 不写 null
    // （`serializeNulls` 关着），没有原因时就没有这个键。写成 `null` 的话官方读回时
    // `getAsString` 会抛异常。
    // Vanilla `addProperty("reason", null)` stores a `JsonNull`, and `StoredUserList.GSON` skips
    // nulls (`serializeNulls` off), so without a reason the key is absent. A written `null`
    // would make vanilla's `getAsString` throw on load.
    if let Some(reason) = &ban.entry.reason {
        object.insert("reason".to_owned(), Value::String(reason.clone()));
    }
}

fn player_bans_json(snapshot: &AdminSnapshot) -> Value {
    Value::Array(
        snapshot
            .order
            .player_bans(&snapshot.player_bans)
            .into_iter()
            .map(|(uuid, ban)| {
                let mut object = Map::new();
                object.insert("uuid".to_owned(), Value::String(uuid.to_string()));
                object.insert("name".to_owned(), Value::String(ban.name.clone()));
                ban_fields(ban, &mut object);
                Value::Object(object)
            })
            .collect(),
    )
}

fn ip_bans_json(snapshot: &AdminSnapshot) -> Value {
    Value::Array(
        snapshot
            .order
            .ip_bans(&snapshot.ip_bans)
            .into_iter()
            .map(|(ip, ban)| {
                let mut object = Map::new();
                object.insert("ip".to_owned(), Value::String(ip.clone()));
                ban_fields(ban, &mut object);
                Value::Object(object)
            })
            .collect(),
    )
}

fn whitelist_json(snapshot: &AdminSnapshot) -> Value {
    Value::Array(
        snapshot
            .order
            .whitelist(&snapshot.whitelist)
            .into_iter()
            .map(|(_, entry)| {
                let mut object = Map::new();
                object.insert("uuid".to_owned(), Value::String(entry.uuid.to_string()));
                object.insert("name".to_owned(), Value::String(entry.name.clone()));
                Value::Object(object)
            })
            .collect(),
    )
}

/// 官方 `StoredUserList.save` 用 Gson 的 pretty printing：两个空格缩进，`toJson` 写完不加换行。
/// `serde_json::Map` 默认按键排序，这里自己按插入顺序写，字段顺序才和官方一致。
fn write_pretty(path: &Path, value: &Value) {
    let text = match pretty_gson(value, 0) {
        Ok(text) => text,
        Err(error) => {
            warn!(%error, path = %path.display(), "could not serialize an admin list");
            return;
        }
    };
    replace_file(path, &text);
}

fn replace_file(path: &Path, text: &str) {
    if let Err(error) = replace_user_file(path, text.as_bytes()) {
        warn!(%error, path = %path.display(), "could not write this list");
    }
}

#[cfg(test)]
mod tests;

/// 按官方 Gson pretty printing 的形状写 JSON：两个空格缩进，对象字段按插入顺序。
fn pretty_gson(value: &Value, depth: usize) -> Result<String, serde_json::Error> {
    let indent = "  ".repeat(depth);
    let child_indent = "  ".repeat(depth + 1);
    Ok(match value {
        Value::Array(entries) => {
            if entries.is_empty() {
                "[]".to_owned()
            } else {
                let mut out = String::from("[\n");
                for (index, entry) in entries.iter().enumerate() {
                    out.push_str(&child_indent);
                    out.push_str(&pretty_gson(entry, depth + 1)?);
                    if index + 1 < entries.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&indent);
                out.push(']');
                out
            }
        }
        Value::Object(entries) => {
            if entries.is_empty() {
                "{}".to_owned()
            } else {
                let mut out = String::from("{\n");
                for (index, (key, entry)) in entries.iter().enumerate() {
                    out.push_str(&child_indent);
                    gson_string(key, &mut out);
                    out.push_str(": ");
                    out.push_str(&pretty_gson(entry, depth + 1)?);
                    if index + 1 < entries.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&indent);
                out.push('}');
                out
            }
        }
        Value::String(text) => {
            let mut out = String::with_capacity(text.len() + 2);
            gson_string(text, &mut out);
            out
        }
        other => serde_json::to_string(other)?,
    })
}

/// Gson `JsonWriter.string` 的转义：`StoredUserList.GSON` 默认 `htmlSafe`，`<`、`>`、`&`、`=`、
/// `'` 写成 `\u003c` 这类；控制字符写成小写十六进制的 `\u00xx`（`\t` 等五个有短写法）；
/// `U+2028` / `U+2029` 也转义；别的非 ASCII 字符原样写。
///
/// Gson `JsonWriter.string` escaping: `StoredUserList.GSON` is `htmlSafe` by default, so `<`,
/// `>`, `&`, `=` and `'` become `\u003c` and friends; control characters become lower-case
/// `\u00xx` (five have short forms like `\t`); `U+2028` / `U+2029` are escaped too; other
/// non-ASCII characters are written as is.
fn gson_string(text: &str, out: &mut String) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\u{c}' => out.push_str("\\f"),
            '<' | '>' | '&' | '=' | '\'' | '\u{2028}' | '\u{2029}' => {
                let _ = write!(out, "\\u{:04x}", u32::from(character));
            }
            control if u32::from(control) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", u32::from(control));
            }
            other => out.push(other),
        }
    }
    out.push('"');
}
