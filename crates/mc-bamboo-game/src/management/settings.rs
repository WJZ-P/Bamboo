//! 设置先写入运行中的世界，再交给已有的配置写盘队列。
//! Update live state before queuing persistence with the existing writer.

use super::{Event, Global, Region, Response, SaveCommand};
use crate::{
    admin::AdminMessage,
    server_properties::{difficulty_name, game_mode_name, parse_difficulty, parse_game_mode},
};
use mc_bamboo_protocol::packet::play::{SetChunkCacheRadius, SetSimulationDistance};
use mc_bamboo_world::director::TicketOp;
use serde_json::{Value, json};

pub(super) fn integer(v: &Value) -> Result<i32, String> {
    v.as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| format!("Not a number: {v}"))
}

fn boolean(v: &Value) -> Result<bool, String> {
    v.as_bool()
        .or_else(|| v.as_i64().map(|n| n as i8 != 0))
        .ok_or_else(|| format!("Not a boolean: {v}"))
}

fn string(v: &Value) -> Result<String, String> {
    v.as_str()
        .map(str::to_owned)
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
    let (name, set) = path
        .strip_suffix("/set")
        .map_or((path, false), |key| (key, true));
    let service = global.management.as_mut().ok_or("Management disabled")?;
    let net = &mut service.network;
    let mut network = false;
    macro_rules! property {
        ($key:literal,$field:expr,$parse:ident) => {{
            if set {
                $field = $parse(v)?;
            }
            ($key, json!($field))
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
            if set && boolean(v)? != global.save_auto {
                global.save_auto = !global.save_auto;
                global.save_requests.push(if global.save_auto {
                    SaveCommand::SaveOn
                } else {
                    SaveCommand::SaveOff
                });
            }
            return Ok(json!(global.save_auto));
        }
        "difficulty" => {
            if set {
                let text = string(v)?;
                let d = parse_difficulty(&text)
                    .filter(|d| difficulty_name(*d) == text)
                    .ok_or_else(|| format!("Unknown element name:{text}"))?;
                global.properties.difficulty = Some(d);
                global.set_difficulty(d);
                region.links.broadcast(&global.difficulty_frames());
            }
            (
                "difficulty",
                json!(difficulty_name(global.state().difficulty)),
            )
        }
        "enforce_allowlist" => {
            if set {
                global.admin.enforce_whitelist = boolean(v)?;
                global.properties.enforce_whitelist = global.admin.enforce_whitelist;
                crate::command::admin::kick_unlisted(global, region);
            }
            ("enforce-whitelist", json!(global.admin.enforce_whitelist))
        }
        "use_allowlist" => {
            if set {
                global.admin.using_whitelist = boolean(v)?;
                region.admin_changes.using_whitelist = true;
                crate::command::admin::kick_unlisted(global, region);
            }
            ("white-list", json!(global.admin.using_whitelist))
        }
        "max_players" => {
            network = true;
            if set {
                net.max_players = integer(v)?;
            }
            ("max-players", json!(net.max_players))
        }
        "pause_when_empty_seconds" => property!(
            "pause-when-empty-seconds",
            global.properties.pause_when_empty_seconds,
            integer
        ),
        "player_idle_timeout" => property!(
            "player-idle-timeout",
            global.admin.idle_timeout_minutes,
            integer
        ),
        "allow_flight" => property!("allow-flight", global.properties.allow_flight, boolean),
        "motd" => connection!("motd", motd, string),
        "spawn_protection_radius" => property!(
            "spawn-protection",
            global.properties.spawn_protection,
            integer
        ),
        "force_game_mode" => {
            if set {
                global.properties.force_game_mode = boolean(v)?;
                force_mode(global, region);
            }
            ("force-gamemode", json!(global.properties.force_game_mode))
        }
        "game_mode" => {
            if set {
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
                json!(game_mode_name(
                    global
                        .properties
                        .game_mode
                        .unwrap_or(global.state().default_game_mode)
                )),
            )
        }
        "view_distance" => {
            if set {
                // 配置保存原值，只有实际追踪半径受限。
                // Keep the requested property, bound only the effective tracking radius.
                let distance = integer(v)?;
                service.view_distance = Some(distance);
                global
                    .ticket_requests
                    .push(TicketOp::ViewDistance(distance.clamp(2, 32)));
                region
                    .links
                    .broadcast(&crate::links::encode_frames(&SetChunkCacheRadius(distance)));
            }
            (
                "view-distance",
                json!(service.view_distance.unwrap_or(region.view_distance)),
            )
        }
        "simulation_distance" => {
            if set {
                global.properties.simulation_distance = integer(v)?;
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
                json!(global.properties.simulation_distance),
            )
        }
        "accept_transfers" => connection!("accepts-transfers", transfers, boolean),
        "status_heartbeat_interval" => connection!("status-heartbeat-interval", heartbeat, integer),
        "operator_user_permission_level" => {
            if set {
                global.properties.op_permission_level = integer(v)?.clamp(0, 4) as u8;
            }
            (
                "op-permission-level",
                json!(global.properties.op_permission_level),
            )
        }
        "hide_online_players" => connection!("hide-online-players", hide_players, boolean),
        "status_replies" => connection!("enable-status", replies, boolean),
        "entity_broadcast_range" => {
            if set {
                global.properties.entity_broadcast_range_percentage = integer(v)?.clamp(10, 1000);
            }
            (
                "entity-broadcast-range-percentage",
                json!(global.properties.entity_broadcast_range_percentage),
            )
        }
        _ => return Err("Unknown setting".into()),
    };
    if set {
        if network && let Some(service) = &global.management {
            (service.send)(Event::Settings(service.network.clone()));
        }
        global.publish(region);
        if let Some(sender) = &global.admin_messages {
            let value = result
                .as_str()
                .map_or_else(|| result.to_string(), str::to_owned);
            let _ = sender.send(AdminMessage::StoreProperty { key, value });
        }
    }
    Ok(result)
}
