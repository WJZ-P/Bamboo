//! 桌面端和网页面板「玩家」页用的名单接口：一次改一条，再把四份名单整个交回去。
//!
//! 和管理端口共用 [`super::lists`] 里改名单的那几个函数，只在两处不同：按 UUID 删除时不查档案，
//! 很久没来的人也删得掉（管理端口照官方，查不到档案就什么都不做）；加人时查不到就报错，不当成
//! 加好了。方法名没有登记给管理端口，网络上调不到。
//!
//! The lists behind the "players" page of the desktop app and the web panel: change one entry,
//! then hand all four lists back. It shares the list changes in [`super::lists`] with the
//! management port and differs in two places. Removing by UUID needs no known profile, so people
//! who have not joined for long can be removed too (the port follows vanilla and does nothing).
//! Adding an unknown player is an error instead of a silent success. The method name is not
//! registered with the management port, so the network cannot reach it.

use super::{Response, lists, online, profile};
use crate::{
    admin::{AdminState, BanListEntry, NameAndId},
    command::admin,
    global::Global,
    region::Region,
};
use serde_json::{Value, json};
use uuid::Uuid;

/// [`super::Request::method`] 里的名字。 / The name in [`super::Request::method`].
pub const METHOD: &str = "bamboo/rosters";

/// 四份名单和白名单开关。过期的封禁不列：它们已经不挡人了。
///
/// The four lists and the whitelist switch. Expired bans are left out; they refuse nobody.
pub fn view(state: &AdminState, now_millis: i64) -> Value {
    let order = &state.order;
    let ban = |entry: &BanListEntry| {
        json!({
            "reason": entry.entry.reason,
            "expiresAtMs": entry.entry.expires_millis,
            "source": entry.entry.source,
        })
    };
    let active = |entry: &BanListEntry| !entry.entry.expired(now_millis);
    let operators: Vec<_> = order
        .ops(&state.ops)
        .into_iter()
        .map(|(id, e)| json!({"id": id.to_string(), "name": e.name, "level": e.entry.level}))
        .collect();
    let whitelist: Vec<_> = order
        .whitelist(&state.whitelist)
        .into_iter()
        .map(|(id, p)| json!({"id": id.to_string(), "name": p.name}))
        .collect();
    let bans: Vec<_> = order
        .player_bans(&state.player_bans)
        .into_iter()
        .filter(|(_, e)| active(e))
        .map(|(id, e)| {
            let mut value = ban(e);
            value["id"] = json!(id.to_string());
            value["name"] = json!(e.name);
            value
        })
        .collect();
    let ip_bans: Vec<_> = order
        .ip_bans(&state.ip_bans)
        .into_iter()
        .filter(|(_, e)| active(e))
        .map(|(ip, e)| {
            let mut value = ban(e);
            value["ip"] = json!(ip);
            value
        })
        .collect();
    json!({
        "whitelistOn": state.using_whitelist,
        "operators": operators,
        "whitelist": whitelist,
        "bans": bans,
        "ipBans": ip_bans,
    })
}

/// 要加的人是谁。在线的按界面给的 UUID 或名字找；不在线的，正版服查档案，离线服按名字算 UUID，
/// 都和 `/op`、`/ban` 一样。开着代理转发时名字算不出代理给的 UUID，只认进过服的。
///
/// Who to add. Online players are found by the given UUID or name. For others an online-mode
/// server looks the profile up and an offline-mode one derives the UUID from the name, like `/op`
/// and `/ban`. Behind a proxy the name does not give the UUID the proxy will send, so only
/// players that joined before are accepted.
fn find(global: &mut Global, region: &Region, arg: &Value) -> Result<NameAndId, String> {
    if arg["id"].is_string() {
        return profile(global, region, &json!({"id": arg["id"]}))?
            .ok_or_else(|| "找不到这名玩家，请改用名字添加。".into());
    }
    let name = arg["name"].as_str().ok_or("没有给玩家名字")?;
    if name.is_empty() || name.len() > 16 || !name.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("玩家名字是 1–16 个英文字母、数字或符号，中间没有空格。".into());
    }
    let dto = json!({"name": name});
    if arg["proxied"] == true && online(region, &dto).is_none() {
        return global.admin.known_player(name).ok_or_else(|| {
            format!("服务器开着代理转发，只能加进过服的玩家。请让「{name}」先进一次服。")
        });
    }
    profile(global, region, &dto)?.ok_or_else(|| {
        format!("找不到叫「{name}」的正版玩家。请检查拼写；拼写没错的话，可能是现在连不上 Mojang。")
    })
}

/// 参数是 `null` 时只看；否则 `{list, action: "add" | "remove", id | name | ip, reason, proxied}`。
///
/// `null` only reads; otherwise the argument is the object above.
pub(super) fn call(global: &mut Global, region: &mut Region, arg: &Value) -> Response {
    if !arg.is_null() {
        change(global, region, arg)?;
    }
    Ok(view(&global.admin, region.now_millis()))
}

fn change(global: &mut Global, region: &mut Region, arg: &Value) -> Result<(), String> {
    let list = arg["list"].as_str().unwrap_or_default();
    match (arg["action"].as_str().unwrap_or_default(), list) {
        ("remove", "ip_bans") => {
            lists::remove(global, region, list, &json!({"ip": arg["ip"]}));
        }
        ("remove", "allowlist" | "operators" | "bans") => {
            let id = arg["id"]
                .as_str()
                .and_then(|id| id.parse::<Uuid>().ok())
                .ok_or("没有给玩家的 UUID")?;
            let entry = lists::entries(&global.admin, list)
                .into_iter()
                .find(|entry| lists::player_of(list, entry)["id"] == id.to_string());
            if let Some(entry) = entry {
                lists::remove(global, region, list, &entry);
            }
            if list == "allowlist" {
                admin::kick_unlisted(global, region);
            }
        }
        ("add", "allowlist" | "operators" | "bans") => {
            let player = find(global, region, arg)?;
            // 已经是管理员的不重写，免得把单独调过的等级改掉。
            // An existing operator is left alone, so a hand-set level survives.
            if list == "operators" && global.admin.op(player.uuid).is_some() {
                return Ok(());
            }
            let mut entry = super::player(player.uuid, &player.name);
            if list != "allowlist" {
                entry = json!({"player": entry});
            }
            if list == "bans" {
                entry["source"] = json!("Server");
                if let Some(reason) = arg["reason"].as_str().filter(|text| !text.is_empty()) {
                    entry["reason"] = json!(reason);
                }
            }
            let addition = lists::addition(global, region, list, player, &entry)?;
            lists::add(global, region, list, addition);
        }
        _ => return Err("不认识的名单操作".into()),
    }
    Ok(())
}
