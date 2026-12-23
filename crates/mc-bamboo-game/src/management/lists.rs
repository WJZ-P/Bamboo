//! 整个参数列表验证完再修改名单。 / Decode the entire list before making changes.

use super::{Global, Region, Response, online, player, profile, roster::List};
use crate::{
    admin::{AdminState, BanEntry, BanListEntry, NameAndId, OpEntry, ban_date},
    command::admin,
};
use mc_bamboo_protocol::text::Component;
use serde_json::{Value, json};
use uuid::Uuid;

pub(crate) fn op(uuid: Uuid, name: &str, entry: OpEntry) -> Value {
    json!({"player":player(uuid,name),"permissionLevel":entry.level,"bypassesPlayerLimit":entry.bypasses_player_limit})
}

pub(crate) fn ban(uuid: Option<Uuid>, entry: &BanListEntry) -> Value {
    let mut value = match uuid {
        Some(uuid) => json!({"player":player(uuid,&entry.name)}),
        None => json!({"ip":entry.name}),
    };
    if let Some(reason) = &entry.entry.reason {
        value["reason"] = json!(reason);
    }
    value["source"] = json!(entry.entry.source);
    if let Some(millis) = entry.entry.expires_millis
        && let Ok(ts) = jiff::Timestamp::from_millisecond(millis)
    {
        value["expires"] = json!(if millis % 1000 == 0 {
            ts.to_string()
        } else {
            format!("{ts:.3}")
        });
    }
    value
}

fn entries(state: &AdminState, list: &str) -> Vec<Value> {
    let order = &state.order;
    match list {
        "allowlist" => order
            .whitelist(&state.whitelist)
            .into_iter()
            .map(|(_, p)| player(p.uuid, &p.name))
            .collect(),
        "operators" => order
            .ops(&state.ops)
            .into_iter()
            .map(|(&id, e)| op(id, &e.name, e.entry))
            .collect(),
        "bans" => order
            .player_bans(&state.player_bans)
            .into_iter()
            .map(|(&id, e)| ban(Some(id), e))
            .collect(),
        "ip_bans" => order
            .ip_bans(&state.ip_bans)
            .into_iter()
            .map(|(_, e)| ban(None, e))
            .collect(),
        _ => Vec::new(),
    }
}

fn change_permission(global: &mut Global, region: &mut Region, id: Uuid, level: Option<u8>) {
    global.set_roster_permission(id, level.unwrap_or(0));
    admin::apply_online_permission(region, id, level.unwrap_or(0), level.is_some());
    region.admin_changes.ops = true;
}

/// 名单条目里写着玩家的那一段。 / The part of a list entry that names the player.
fn player_of<'a>(list: &str, entry: &'a Value) -> &'a Value {
    if list == "allowlist" {
        entry
    } else {
        &entry["player"]
    }
}

/// 解除一个 IP 封禁，返回那个地址；本来就没封的是空的。
/// Lift an IP ban and return the address, or nothing when it was not banned.
pub(super) fn pardon_ip(global: &mut Global, region: &mut Region, ip: &str) -> Option<String> {
    if !global.admin.pardon_ip(ip) {
        return None;
    }
    region.admin_changes.ip_bans = true;
    if let Some(service) = &global.management {
        service.notify("ip_bans/removed", Some(json!(ip)));
    }
    Some(ip.to_owned())
}

/// 从一份名单里按 UUID 移除，返回他的名字；本来就不在的是空的。
/// Take someone off a list by UUID and return their name, or nothing when they were not on it.
pub(super) fn remove_player(
    global: &mut Global,
    region: &mut Region,
    list: List,
    id: Uuid,
) -> Option<String> {
    let state = &mut global.admin;
    let told = global.management.is_some();
    let (name, value) = match list {
        List::Operators => {
            let entry = state.ops.get(&id)?;
            let name = entry.name.clone();
            let value = told.then(|| op(id, &name, entry.entry));
            state.deop_player(id);
            change_permission(global, region, id, None);
            (name, value)
        }
        List::Whitelist => {
            let name = state.whitelist.get(&id)?.name.clone();
            state.unwhitelist_player(id);
            region.admin_changes.whitelist = true;
            let value = told.then(|| player(id, &name));
            (name, value)
        }
        List::Bans => {
            let name = state.player_bans.get(&id)?.name.clone();
            state.pardon_player(id);
            region.admin_changes.player_bans = true;
            let value = told.then(|| player(id, &name));
            (name, value)
        }
        List::IpBans => return None,
    };
    if let Some(service) = &global.management {
        service.notify(&format!("{}/removed", path(list)), value);
    }
    Some(name)
}

/// 管理协议里这份名单的路径。 / The list's path in the management protocol.
fn path(list: List) -> &'static str {
    match list {
        List::Operators => "operators",
        List::Whitelist => "allowlist",
        List::Bans => "bans",
        List::IpBans => "ip_bans",
    }
}

/// 移除名单里现有的一条。 / Remove an existing entry of a list.
fn remove(global: &mut Global, region: &mut Region, list: List, entry: &Value) {
    if list == List::IpBans {
        if let Some(ip) = entry["ip"].as_str() {
            pardon_ip(global, region, ip);
        }
    } else if let Some(id) = player_of(path(list), entry)["id"]
        .as_str()
        .and_then(|id| id.parse().ok())
    {
        remove_player(global, region, list, id);
    }
}

pub(super) enum Addition {
    Allowed(NameAndId),
    Operator(NameAndId, OpEntry),
    Banned(Option<Uuid>, BanListEntry),
}

impl Addition {
    fn list(&self) -> List {
        match self {
            Self::Allowed(_) => List::Whitelist,
            Self::Operator(..) => List::Operators,
            Self::Banned(Some(_), _) => List::Bans,
            Self::Banned(None, _) => List::IpBans,
        }
    }

    fn value(&self) -> Value {
        match self {
            Self::Allowed(p) => player(p.uuid, &p.name),
            Self::Operator(p, e) => op(p.uuid, &p.name, *e),
            Self::Banned(id, e) => ban(*id, e),
        }
    }

    fn apply(self, global: &mut Global, region: &mut Region) {
        match self {
            Self::Allowed(p) => {
                global.admin.whitelist_player(p);
                region.admin_changes.whitelist = true;
            }
            Self::Operator(p, e) => {
                let id = p.uuid;
                global.admin.op_player(p, e.level);
                if let Some(stored) = global.admin.ops.get_mut(&id) {
                    stored.entry = e;
                }
                change_permission(global, region, id, Some(e.level));
            }
            Self::Banned(Some(id), entry) => {
                global.admin.ban_player(id, entry);
                region.admin_changes.player_bans = true;
                admin::kick_by_uuid(region, id, "multiplayer.disconnect.banned");
            }
            Self::Banned(None, entry) => {
                let ip = entry.name.clone();
                global.admin.ban_ip(ip.clone(), entry);
                region.admin_changes.ip_bans = true;
                let targets: Vec<_> = region
                    .players
                    .keys()
                    .copied()
                    .filter(|&id| region.peer_ip(id) == Some(&ip))
                    .collect();
                let reason = Component::translate("multiplayer.disconnect.ip_banned", []);
                for id in targets {
                    region.links.kick(id, &reason);
                }
            }
        }
    }
}

fn optional_str<'a>(v: &'a Value, key: &str) -> Result<Option<&'a str>, String> {
    v.get(key)
        .map(|val| {
            val.as_str()
                .ok_or_else(|| format!("Expected string for {key}"))
        })
        .transpose()
}

fn parse_ban(region: &Region, v: &Value, name: String) -> Result<BanListEntry, String> {
    let expires_millis = optional_str(v, "expires")?
        .map(|s| {
            s.parse::<jiff::Timestamp>()
                .map(|ts| ts.as_millisecond())
                .map_err(|_| "Invalid expiry")
        })
        .transpose()?;
    Ok(BanListEntry {
        name,
        entry: BanEntry {
            source: optional_str(v, "source")?
                .unwrap_or("Management server")
                .into(),
            reason: optional_str(v, "reason")?.map(str::to_owned),
            created: ban_date(region.now_millis()),
            expires: expires_millis.map(ban_date),
            expires_millis,
        },
    })
}

fn parse(
    global: &mut Global,
    region: &Region,
    list: &str,
    set: bool,
    v: &Value,
) -> Result<Option<Addition>, String> {
    if !v.is_object() {
        return Err("Expected object".into());
    }
    if list == "ip_bans" {
        let ip = optional_str(v, "ip")?;
        let name = if set {
            ip.ok_or("Expected ip")?
        } else if let Some(ip) = ip.filter(|s| s.parse::<std::net::IpAddr>().is_ok()) {
            ip
        } else if let Some(ip) = online(region, &v["player"]).and_then(|id| region.peer_ip(id)) {
            ip
        } else {
            return Ok(None);
        };
        return Ok(Some(Addition::Banned(
            None,
            parse_ban(region, v, name.into())?,
        )));
    }
    let Some(p) = profile(global, region, player_of(list, v))? else {
        return Ok(None);
    };
    addition(global, region, list, p, v).map(Some)
}

/// 把已经认出来的玩家和条目里的其余内容拼成一项。
/// Combine a resolved player with the rest of the entry.
fn addition(
    global: &Global,
    region: &Region,
    list: &str,
    p: NameAndId,
    v: &Value,
) -> Result<Addition, String> {
    Ok(match list {
        "allowlist" => Addition::Allowed(p),
        "operators" => {
            let previous = global.admin.op(p.uuid);
            let level = v
                .get("permissionLevel")
                .map(|level| level.as_i64().ok_or("Expected permission level"))
                .transpose()?
                .map(|n| n.clamp(0, 4) as u8)
                .unwrap_or(global.properties.op_permission_level);
            let bypasses_player_limit = v
                .get("bypassesPlayerLimit")
                .map(|v| v.as_bool().ok_or("Expected bypass flag"))
                .transpose()?
                .unwrap_or_else(|| previous.is_some_and(|e| e.bypasses_player_limit));
            Addition::Operator(
                p,
                OpEntry {
                    level,
                    bypasses_player_limit,
                },
            )
        }
        "bans" => Addition::Banned(Some(p.uuid), parse_ban(region, v, p.name)?),
        _ => return Err("Unknown list".into()),
    })
}

/// 改名单并通知管理端口。 / Change the list and notify the management port.
pub(super) fn add(global: &mut Global, region: &mut Region, change: Addition) {
    let list = change.list();
    let value = global.management.is_some().then(|| change.value());
    change.apply(global, region);
    if let Some(service) = &global.management {
        service.notify(&format!("{}/added", path(list)), value);
    }
}

pub(super) fn call(
    global: &mut Global,
    region: &mut Region,
    method: &str,
    arg: &Value,
) -> Response {
    let (list, action) = method.split_once('/').unwrap_or((method, ""));
    let which = match list {
        "allowlist" => List::Whitelist,
        "operators" => List::Operators,
        "bans" => List::Bans,
        "ip_bans" => List::IpBans,
        _ => return Err("Unknown list".into()),
    };
    let existing = entries(&global.admin, list);
    if action.is_empty() {
        return Ok(Value::Array(existing));
    }
    let input = if action == "clear" {
        &[][..]
    } else {
        arg.as_array().ok_or("Expected list")?.as_slice()
    };
    match action {
        "remove" => {
            let mut targets = Vec::new();
            for value in input {
                if list == "ip_bans" {
                    targets.push(json!({"ip":value.as_str().ok_or("Expected ip")?}));
                } else if let Some(p) = profile(global, region, value)? {
                    let key = p.uuid.to_string();
                    if let Some(entry) = existing.iter().find(|e| player_of(list, e)["id"] == key) {
                        targets.push(entry.clone());
                    }
                }
            }
            for entry in targets {
                remove(global, region, which, &entry);
            }
        }
        "add" | "set" | "clear" => {
            let mut changes = Vec::new();
            for value in input {
                if let Some(change) = parse(global, region, list, action == "set", value)? {
                    changes.push((change.value(), change));
                }
            }
            if action != "add" {
                for old in &existing {
                    if !changes.iter().any(|(v, _)| v == old) {
                        remove(global, region, which, old);
                    }
                }
            }
            for (value, change) in changes {
                if action == "set" && existing.contains(&value) {
                    continue;
                }
                add(global, region, change);
            }
        }
        _ => return Err("Unknown list action".into()),
    }
    if matches!(action, "set" | "remove") && list == "allowlist" {
        admin::kick_unlisted(global, region);
    }
    Ok(Value::Array(entries(&global.admin, list)))
}
