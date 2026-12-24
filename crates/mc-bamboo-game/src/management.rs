//! 已认证的管理请求只在主控借齐玩家之后执行。
//! Authenticated management calls run on the master with all players borrowed.

pub mod carried;
pub(crate) mod lists;
pub mod panel;
pub mod roster;
#[cfg(any(test, feature = "oracle-samples"))]
mod sample;
mod settings;
#[cfg(test)]
mod tests;
#[cfg(any(test, feature = "oracle-samples"))]
pub use sample::Sample;
pub use settings::SettingValue;

use crate::{
    admin::NameAndId, global::Global, inbound::PlayerId, region::Region, save_session::SaveCommand,
};
use mc_bamboo_data::gamerules::{GameRuleKind, RULES};
use mc_bamboo_protocol::{
    GAME_VERSION, PROTOCOL_VERSION,
    text::{Component, TranslateArg},
};
use serde_json::{Value, json};
use uuid::Uuid;

/// 管理请求的返回值或参数错误。 / Result or parameter error.
pub type Response = Result<Value, String>;

/// 异步交付结果。 / Asynchronous result delivery.
pub type Reply = Box<dyn FnOnce(Response) + Send>;

/// 网络层已经核验来源和参数名。 / Caller and parameter name were checked by the transport.
pub struct Request {
    /// 方法路径。 / Registered method path.
    pub method: &'static str,
    /// 位置参数或按名参数的值。 / Single positional or named argument.
    pub argument: Value,
    /// 不阻塞的回复。 / Nonblocking response.
    pub reply: Reply,
}

/// 连接层也需要的服务器设置。 / Live settings also used by connections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetworkSettings {
    /// 状态页文字。 / Status description.
    pub motd: String,
    /// 玩家上限。 / Admission limit.
    pub max_players: i32,
    /// 隐藏样本。 / Hide the player sample.
    pub hide_players: bool,
    /// 是否响应状态请求。 / Answer status requests.
    pub replies: bool,
    /// 接受转移。 / Accept transfers.
    pub transfers: bool,
    /// 心跳间隔，秒。 / Heartbeat interval in seconds.
    pub heartbeat: i32,
}

/// 运行中能改的设置里，世界自己不存的那几项。没配管理端口时也有：界面一样要能改。
///
/// The settings that can change at run time and have no other home in the world. They are here
/// without a management port too, as the admin UI changes them as well.
pub(crate) struct LiveSettings {
    network: NetworkSettings,
    view_distance: Option<i32>,
}

impl LiveSettings {
    pub(crate) fn new(network: NetworkSettings) -> Self {
        Self {
            network,
            view_distance: None,
        }
    }

    pub(crate) fn max_players(&self) -> i32 {
        self.network.max_players
    }
}

/// 世界线程交给网络层的一条通知，发送给所有已认证连接。
/// A notification from the world to the network, broadcast to authenticated connections.
pub type Notification = Value;

/// 存档升级器报告的阶段。 / Phases supplied by a world upgrader.
pub enum WorldUpgrade<'a> {
    /// 开始。 / Started.
    Started,
    /// 已处理的比例。 / Fraction processed.
    Progress(f32),
    /// 成功。 / Completed.
    Finished,
    /// 错误说明。 / Failure message.
    Failed(&'a str),
}

/// 管理功能启用时才创建。 / Only installed when management is enabled.
pub struct Service {
    saves: std::collections::BTreeMap<PlayerId, Reply>,
    send: Box<dyn Fn(Notification) + Send + Sync>,
}

impl Service {
    /// 网络层提供非阻塞的事件投递函数。 / Supply a nonblocking event sink.
    pub fn new(send: impl Fn(Notification) + Send + Sync + 'static) -> Self {
        Self {
            saves: Default::default(),
            send: Box::new(send),
        }
    }
    // 保存栅栏用来源关联回执。负数留给非玩家来源，每次请求各用一个。
    // Save barriers carry the source. Use a distinct non-player ID per outstanding request.
    pub(crate) fn save(&mut self, reply: Reply) -> PlayerId {
        let mut id = PlayerId(i32::MIN + 3);
        while self.saves.contains_key(&id) {
            id.0 += 1;
        }
        self.saves.insert(id, reply);
        id
    }

    pub(crate) fn saved(&mut self, id: PlayerId, ok: bool) -> bool {
        self.notify("server/saved", None);
        if let Some(reply) = self.saves.remove(&id) {
            reply(Ok(Value::Bool(ok)));
            true
        } else {
            false
        }
    }

    /// 只转发实际收到的升级事件。 / Forward only reported upgrade events.
    pub fn world_upgrade(&self, event: WorldUpgrade<'_>) {
        let (path, value) = match event {
            WorldUpgrade::Started => ("world/upgrade_started", None),
            WorldUpgrade::Progress(fraction) => ("world/upgrade_progress", Some(json!(fraction))),
            WorldUpgrade::Finished => ("world/upgrade_finished", None),
            WorldUpgrade::Failed(reason) => ("world/upgrade_failed", Some(json!(reason))),
        };
        self.notify(path, value);
    }

    pub(crate) fn notify(&self, path: &str, arg: Option<Value>) {
        (self.send)(notification(path, arg));
    }
}

/// 无参通知省略 params。 / Parameterless notifications omit params.
pub fn notification(path: &str, arg: Option<Value>) -> Value {
    let mut event = json!({"jsonrpc":"2.0","method":format!("minecraft:notification/{path}")});
    if let Some(arg) = arg {
        event["params"] = Value::Array(vec![arg]);
    }
    event
}

pub(crate) fn player(uuid: Uuid, name: &str) -> Value {
    json!({"id":uuid.to_string(),"name":name})
}

fn players(global: &Global) -> Value {
    Value::Array(
        global
            .roster_players()
            .map(|(_, uuid, name)| player(uuid, name))
            .collect(),
    )
}

fn online(region: &Region, dto: &Value) -> Option<PlayerId> {
    region.players.iter().find_map(|(id, p)| {
        let matches = if let Some(uuid) = dto.get("id") {
            uuid.as_str()?.parse::<Uuid>().ok()? == p.uuid
        } else {
            p.name.eq_ignore_ascii_case(dto["name"].as_str()?)
        };
        matches.then_some(*id)
    })
}

fn profile(global: &mut Global, region: &Region, dto: &Value) -> Result<Option<NameAndId>, String> {
    if !dto.is_object() {
        return Err("Expected player".into());
    }
    if let Some(p) = online(region, dto).and_then(|id| region.players.get(&id)) {
        return Ok(Some(NameAndId {
            uuid: p.uuid,
            name: p.name.clone(),
        }));
    }
    if let Some(id) = dto.get("id") {
        let uuid = id
            .as_str()
            .and_then(|v| v.parse::<Uuid>().ok())
            .ok_or("Invalid UUID")?;
        return Ok(global.admin.user_cache.by_id(uuid));
    }
    let Some(name) = dto.get("name") else {
        return Ok(None);
    };
    let name = name.as_str().ok_or("Expected player name")?;
    Ok(if region.online_mode {
        global.resolve_profile(name)
    } else {
        Some(NameAndId {
            uuid: crate::command::admin::offline_uuid(name),
            name: name.into(),
        })
    })
}

fn message(value: &Value) -> Option<Component> {
    if let Some(key) = value["translatable"].as_str() {
        let args = value["translatableParams"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(TranslateArg::from);
        return Some(Component::translate(key, args));
    }
    value["literal"].as_str().map(Component::text)
}

fn required<'a>(object: &'a Value, key: &str) -> Result<&'a Value, String> {
    object
        .get(key)
        .ok_or_else(|| format!("No key {key} in MapLike[{object}]"))
}

fn system_message(region: &mut Region, arg: &Value) -> Response {
    let overlay = required(arg, "overlay")?
        .as_bool()
        .ok_or_else(|| format!("Not a boolean: {}", arg["overlay"]))?;
    required(arg, "message")?;
    let Some(content) = message(&arg["message"]) else {
        return Ok(json!(false));
    };
    let targets: Vec<_> = if let Some(targets) = arg.get("receivingPlayers") {
        let targets = targets.as_array().ok_or("Expected receivingPlayers")?;
        if targets.is_empty() {
            return Ok(json!(false));
        }
        targets
            .iter()
            .filter_map(|dto| online(region, dto))
            .collect()
    } else {
        region.players.keys().copied().collect()
    };
    for id in targets {
        crate::chat::send_system_message(region, id, &content, overlay);
    }
    Ok(json!(true))
}

fn kick(region: &mut Region, arg: &Value) -> Response {
    let entries = arg.as_array().ok_or("Expected kick list")?;
    for entry in entries {
        if !required(entry, "player")?.is_object() {
            return Err("Expected player".into());
        }
    }
    let mut kicked = Vec::new();
    for entry in entries {
        let Some(id) = online(region, &entry["player"]) else {
            continue;
        };
        let p = &region.players[&id];
        let mut dto = json!({});
        if entry["player"].get("id").is_some() {
            dto["id"] = json!(p.uuid.to_string());
        }
        if let Some(name) = entry["player"]["name"].as_str() {
            dto["name"] = json!(name);
        }
        kicked.push(dto);
        let reason = message(&entry["message"])
            .unwrap_or_else(|| Component::translate("multiplayer.disconnect.kicked", []));
        region.links.kick(id, &reason);
    }
    Ok(Value::Array(kicked))
}

pub(crate) fn rule(global: &Global, index: usize) -> Value {
    let def = &RULES[index];
    match def.kind {
        GameRuleKind::Bool => {
            json!({"type":"boolean","key":def.identifier,"value":global.rules().bool(index)})
        }
        GameRuleKind::Int => {
            json!({"type":"integer","key":def.identifier,"value":global.rules().int(index)})
        }
    }
}

fn change_rule(global: &mut Global, region: &mut Region, arg: &Value) -> Response {
    let key = required(arg, "key")?
        .as_str()
        .ok_or("Expected game rule key")?;
    let index = RULES
        .iter()
        .position(|r| r.enabled && (r.name == key || r.identifier == key))
        .ok_or_else(|| {
            let id = if key.contains(':') {
                key.to_owned()
            } else {
                format!("minecraft:{key}")
            };
            format!(
                "Unknown registry key in ResourceKey[minecraft:root / minecraft:game_rule]: {id}"
            )
        })?;
    let def = &RULES[index];
    let value = required(arg, "value")?;
    let text = match def.kind {
        GameRuleKind::Bool => value
            .as_bool()
            .ok_or_else(|| format!("Not a boolean: {value}"))?
            .to_string(),
        GameRuleKind::Int => {
            let number = settings::integer(value)?;
            if !(def.min..=def.max).contains(&number) {
                return Err(format!(
                    "Value {number} outside of range [{}:{}]",
                    def.min, def.max
                ));
            }
            number.to_string()
        }
    };
    match global.rules_mut().assign(index, &text) {
        crate::gamerules::Assignment::Updated(_) => {
            global.publish(region);
            crate::gamerules::on_rule_changed(global, region, index);
        }
        crate::gamerules::Assignment::Unchanged(_) => {
            if let Some(service) = &global.management {
                service.notify("gamerules/updated", Some(rule(global, index)));
            }
        }
        _ => return Err("Invalid game rule value".into()),
    }
    Ok(rule(global, index))
}

pub(crate) fn call(
    global: &mut Global,
    region: &mut Region,
    method: &str,
    arg: &Value,
) -> Response {
    match method {
        "players" => Ok(players(global)),
        "players/kick" => kick(region, arg),
        "server/status" => {
            let mut status = json!({"started":true});
            let entries = players(global);
            if entries.as_array().is_some_and(|a| !a.is_empty()) {
                status["players"] = entries;
            }
            status["version"] = json!({"name":GAME_VERSION,"protocol":PROTOCOL_VERSION});
            Ok(status)
        }
        "server/stop" => {
            global.admin.stop_requested = true;
            Ok(json!(true))
        }
        "server/save" => {
            let flush = arg.as_bool().ok_or("Expected flush")?;
            global.save_requests.push(SaveCommand::SaveAll {
                flush,
                source: crate::command::console::RCON,
            });
            Ok(json!(true))
        }
        "server/system_message" => system_message(region, arg),
        "gamerules" => Ok(Value::Array(
            RULES
                .iter()
                .enumerate()
                .filter(|(_, r)| r.enabled)
                .map(|(i, _)| rule(global, i))
                .collect(),
        )),
        "gamerules/update" => change_rule(global, region, arg),
        _ if method.starts_with("serversettings/") => {
            settings::call(global, region, &method[15..], arg)
        }
        _ => lists::call(global, region, method, arg),
    }
}
