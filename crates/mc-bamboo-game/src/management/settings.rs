//! 设置先写入运行中的世界，再交给已有的配置写盘队列。
//! Update live state before queuing persistence with the existing writer.

use super::{Global, Region, Response, SaveCommand};
use crate::{
    admin::AdminMessage,
    server_properties::{difficulty_name, game_mode_name, parse_difficulty, parse_game_mode},
};
use mc_bamboo_protocol::packet::play::{SetChunkCacheRadius, SetSimulationDistance};
use mc_bamboo_world::director::TicketOp;
use serde_json::Value;

/// 一项设置的值。界面在进程里直接给有类型的值，世界线程不碰 JSON。
/// A setting's value. The admin UI hands typed values over within the process, so the world thread
/// never touches JSON for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingValue {
    /// 开关。 / A switch.
    Bool(bool),
    /// 数。 / A number.
    Int(i32),
    /// 文字，难度、模式这样的名字也是。 / Text, names such as a difficulty included.
    Text(String),
}

impl SettingValue {
    /// 写进 `server.properties` 的样子。 / As written in `server.properties`.
    pub fn property(&self) -> String {
        match self {
            Self::Bool(value) => value.to_string(),
            Self::Int(value) => value.to_string(),
            Self::Text(value) => value.clone(),
        }
    }
}

impl From<bool> for SettingValue {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<i32> for SettingValue {
    fn from(value: i32) -> Self {
        Self::Int(value)
    }
}

impl From<&str> for SettingValue {
    fn from(value: &str) -> Self {
        Self::Text(value.to_owned())
    }
}

impl From<SettingValue> for Value {
    fn from(value: SettingValue) -> Self {
        match value {
            SettingValue::Bool(value) => value.into(),
            SettingValue::Int(value) => value.into(),
            SettingValue::Text(value) => value.into(),
        }
    }
}

/// 要设成什么：管理协议来的是 JSON，界面来的有类型。
/// What to set: JSON from the management protocol, typed from the admin UI.
#[derive(Clone, Copy)]
enum Given<'a> {
    Json(&'a Value),
    Typed(&'a SettingValue),
}

impl std::fmt::Display for Given<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(value) => value.fmt(f),
            Self::Typed(value) => f.write_str(&value.property()),
        }
    }
}

pub(super) fn integer(v: &Value) -> Result<i32, String> {
    int(Given::Json(v))
}

fn int(v: Given<'_>) -> Result<i32, String> {
    match v {
        Given::Json(json) => json.as_i64().and_then(|n| i32::try_from(n).ok()),
        Given::Typed(SettingValue::Int(value)) => Some(*value),
        Given::Typed(_) => None,
    }
    .ok_or_else(|| format!("Not a number: {v}"))
}

fn boolean(v: Given<'_>) -> Result<bool, String> {
    match v {
        Given::Json(json) => json
            .as_bool()
            .or_else(|| json.as_i64().map(|n| n as i8 != 0)),
        Given::Typed(SettingValue::Bool(value)) => Some(*value),
        Given::Typed(_) => None,
    }
    .ok_or_else(|| format!("Not a boolean: {v}"))
}

fn string(v: Given<'_>) -> Result<String, String> {
    match v {
        Given::Json(json) => json.as_str().map(str::to_owned),
        Given::Typed(SettingValue::Text(value)) => Some(value.clone()),
        Given::Typed(_) => None,
    }
    .ok_or_else(|| format!("Not a string: {v}"))
}

fn force_mode(global: &mut Global, region: &mut Region) {
    if !global.properties.force_game_mode {
        return;
    }
    let mode = global.state().default_game_mode;
    for id in region.players.keys().copied().collect::<Vec<_>>() {
        if crate::command::set_mode(region, id, mode)
            && let Some(frames) = global.set_game_mode(id, mode)
        {
            region.links.broadcast(&frames);
        }
    }
}

pub(super) fn call(global: &mut Global, region: &mut Region, path: &str, v: &Value) -> Response {
    let (name, given) = path
        .strip_suffix("/set")
        .map_or((path, None), |key| (key, Some(Given::Json(v))));
    run(global, region, name, given).map(Value::from)
}

/// 界面改一项，和管理协议的 `serversettings/{name}/set` 是同一条路：马上生效，再写回
/// `server.properties`。
///
/// Set one from the admin UI, the same path as `serversettings/{name}/set` of the management
/// protocol: in effect at once and written back to `server.properties`.
pub(crate) fn set(
    global: &mut Global,
    region: &mut Region,
    name: &str,
    value: &SettingValue,
) -> Result<SettingValue, String> {
    run(global, region, name, Some(Given::Typed(value)))
}

fn run(
    global: &mut Global,
    region: &mut Region,
    name: &str,
    given: Option<Given<'_>>,
) -> Result<SettingValue, String> {
    let live = global.live_settings.as_mut().ok_or("Management disabled")?;
    let net = &mut live.network;
    let mut network = false;
    macro_rules! property {
        ($key:literal,$field:expr,$parse:ident) => {{
            if let Some(v) = given {
                $field = $parse(v)?;
            }
            ($key, SettingValue::from($field))
        }};
    }
    macro_rules! connection {
        ($key:literal,$field:ident,$parse:ident) => {{
            network = true;
            property!($key, net.$field, $parse)
        }};
    }
    let (key, result) = match name {
        "autosave" => {
            if let Some(v) = given
                && boolean(v)? != global.save_auto
            {
                global.save_auto = !global.save_auto;
                global.save_requests.push(if global.save_auto {
                    SaveCommand::SaveOn
                } else {
                    SaveCommand::SaveOff
                });
            }
            return Ok(global.save_auto.into());
        }
        "difficulty" => {
            if let Some(v) = given {
                let text = string(v)?;
                let d = parse_difficulty(&text)
                    .filter(|d| difficulty_name(*d) == text)
                    .ok_or_else(|| format!("Unknown element name:{text}"))?;
                // 极限模式的世界改不动。界面存的难度留在文件里给下一个世界，不拿「困难」盖掉它。
                // A hardcore world will not change. What the UI saved stays in the file for the
                // next world instead of being overwritten with "hard".
                if matches!(v, Given::Typed(_)) && global.state().hardcore {
                    return Ok(difficulty_name(global.state().difficulty).into());
                }
                global.properties.difficulty = Some(d);
                global.set_difficulty(d);
                region.links.broadcast(&global.difficulty_frames());
            }
            (
                "difficulty",
                SettingValue::from(difficulty_name(global.state().difficulty)),
            )
        }
        "enforce_allowlist" => {
            if let Some(v) = given {
                global.admin.enforce_whitelist = boolean(v)?;
                global.properties.enforce_whitelist = global.admin.enforce_whitelist;
                crate::command::admin::kick_unlisted(global, region);
            }
            (
                "enforce-whitelist",
                SettingValue::from(global.admin.enforce_whitelist),
            )
        }
        "use_allowlist" => {
            if let Some(v) = given {
                global.admin.using_whitelist = boolean(v)?;
                region.admin_changes.using_whitelist = true;
                crate::command::admin::kick_unlisted(global, region);
            }
            (
                "white-list",
                SettingValue::from(global.admin.using_whitelist),
            )
        }
        "max_players" => {
            network = true;
            if let Some(v) = given {
                net.max_players = int(v)?;
            }
            ("max-players", SettingValue::from(net.max_players))
        }
        "pause_when_empty_seconds" => property!(
            "pause-when-empty-seconds",
            global.properties.pause_when_empty_seconds,
            int
        ),
        "player_idle_timeout" => property!(
            "player-idle-timeout",
            global.admin.idle_timeout_minutes,
            int
        ),
        "allow_flight" => property!("allow-flight", global.properties.allow_flight, boolean),
        "motd" => {
            network = true;
            if let Some(v) = given {
                net.motd = string(v)?;
            }
            ("motd", SettingValue::from(net.motd.as_str()))
        }
        "spawn_protection_radius" => {
            property!("spawn-protection", global.properties.spawn_protection, int)
        }
        "force_game_mode" => {
            if let Some(v) = given {
                global.properties.force_game_mode = boolean(v)?;
                force_mode(global, region);
            }
            (
                "force-gamemode",
                SettingValue::from(global.properties.force_game_mode),
            )
        }
        "game_mode" => {
            if let Some(v) = given {
                let text = string(v)?;
                let mode = parse_game_mode(&text);
                if game_mode_name(mode) != text {
                    return Err(format!("Unknown element name:{text}"));
                }
                global.properties.game_mode = Some(mode);
                global.state_mut().default_game_mode = mode;
                force_mode(global, region);
            }
            (
                "gamemode",
                SettingValue::from(game_mode_name(
                    global
                        .properties
                        .game_mode
                        .unwrap_or(global.state().default_game_mode),
                )),
            )
        }
        "view_distance" => {
            if let Some(v) = given {
                // 配置保存原值，只有实际追踪半径受限。
                // Keep the requested property, bound only the effective tracking radius.
                let distance = int(v)?;
                live.view_distance = Some(distance);
                global
                    .ticket_requests
                    .push(TicketOp::ViewDistance(distance.clamp(2, 32)));
                region
                    .links
                    .broadcast(&crate::links::encode_frames(&SetChunkCacheRadius(distance)));
            }
            (
                "view-distance",
                SettingValue::from(live.view_distance.unwrap_or(region.view_distance)),
            )
        }
        "simulation_distance" => {
            if let Some(v) = given {
                global.properties.simulation_distance = int(v)?;
                global.ticket_requests.push(TicketOp::SimulationDistance(
                    global.properties.simulation_distance,
                ));
                region
                    .links
                    .broadcast(&crate::links::encode_frames(&SetSimulationDistance(
                        global.properties.simulation_distance,
                    )));
            }
            (
                "simulation-distance",
                SettingValue::from(global.properties.simulation_distance),
            )
        }
        "accept_transfers" => connection!("accepts-transfers", transfers, boolean),
        "status_heartbeat_interval" => connection!("status-heartbeat-interval", heartbeat, int),
        "operator_user_permission_level" => {
            if let Some(v) = given {
                global.properties.op_permission_level = int(v)?.clamp(0, 4) as u8;
            }
            (
                "op-permission-level",
                SettingValue::from(i32::from(global.properties.op_permission_level)),
            )
        }
        "hide_online_players" => connection!("hide-online-players", hide_players, boolean),
        "status_replies" => connection!("enable-status", replies, boolean),
        "entity_broadcast_range" => {
            if let Some(v) = given {
                global.properties.entity_broadcast_range_percentage = int(v)?.clamp(10, 1000);
            }
            (
                "entity-broadcast-range-percentage",
                SettingValue::from(global.properties.entity_broadcast_range_percentage),
            )
        }
        _ => return Err("Unknown setting".into()),
    };
    if given.is_some() {
        global.publish(region);
        if let Some(sender) = &global.admin_messages {
            // 连接层用的那几项由写盘线程换上，世界线程不去碰它的锁。
            // The writer thread swaps in what connections use; the world thread stays off that
            // lock.
            if network && let Some(live) = &global.live_settings {
                let _ = sender.send(AdminMessage::Network(live.network.clone()));
            }
            let _ = sender.send(AdminMessage::StoreProperty {
                key,
                value: result.property(),
            });
        }
    }
    Ok(result)
}
