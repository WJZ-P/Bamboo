//! 管理协议的内存世界。 / In-memory management fixture.

use super::*;
use std::sync::mpsc;

/// 复用正式的管理方法和名单状态。 / Exercise live management calls and admin state.
pub struct Sample {
    global: Global,
    region: Region,
    events: mpsc::Receiver<Event>,
    writes: mpsc::Receiver<crate::admin::AdminMessage>,
}

impl Default for Sample {
    fn default() -> Self {
        let mut global = Global::default();
        let mut region = Region::new(10, 20, false);
        region.clock_millis = Some(1_700_000_000_000);
        let (send, events) = mpsc::channel();
        let (admin, writes) = mpsc::channel();
        global.admin_messages = Some(admin);
        let settings = NetworkSettings {
            motd: "A Minecraft Server".into(),
            max_players: 20,
            hide_players: false,
            replies: true,
            transfers: false,
            heartbeat: 0,
        };
        global.management = Some(Box::new(Service::new(settings, move |v| {
            let _ = send.send(v);
        })));
        Self {
            global,
            region,
            events,
            writes,
        }
    }
}

impl Sample {
    /// 执行一条管理请求。 / Execute a management request.
    pub fn invoke(&mut self, method: &str, arg: &Value) -> Response {
        call(&mut self.global, &mut self.region, method, arg)
    }
    /// 规则落盘格式。 / Persisted rule values.
    pub fn rules(&self) -> Value {
        self.global
            .rules()
            .enabled_values()
            .into_iter()
            .map(|(k, v)| {
                (
                    k.trim_start_matches("minecraft:").to_owned(),
                    Value::String(v),
                )
            })
            .collect()
    }

    /// 最近的保存请求。 / Last requested flush flag.
    pub fn flushed(&self) -> bool {
        matches!(
            self.global.save_requests.last(),
            Some(SaveCommand::SaveAll { flush: true, .. })
        )
    }

    /// 是否收到了停服请求。 / Whether shutdown was requested.
    pub fn stopped(&self) -> bool {
        self.global.admin.stop_requested
    }

    /// 模拟外部事件源。 / Supply external events.
    pub fn event(&mut self, name: &str) -> Result<(), String> {
        use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
        let id = PlayerId(1);
        let uuid = Uuid::from_u128(1);
        let (path, arg) = match name {
            "joined" => {
                let game_mode = GameMode::Creative;
                self.region.insert_player(crate::player::Player::new(
                    id,
                    uuid,
                    "Keeper".into(),
                    game_mode,
                    ClientInformation::default(),
                    mc_bamboo_core::Vec3::new(8.5, 64.0, 8.5),
                ));
                self.global.add_player(
                    id,
                    crate::global::RosterEntry {
                        uuid,
                        name: "Keeper".into(),
                        properties: Vec::new(),
                        game_mode,
                        latency: 0,
                        permission_level: 0,
                        joined_ms: 0,
                        show_hat: true,
                        chat_session: None,
                    },
                );
                return Ok(());
            }
            "left" => {
                self.global.remove_player(id);
                self.region.remove_player(id);
                return Ok(());
            }
            "heartbeat" => (
                "server/status",
                Some(self.invoke("server/status", &Value::Null)?),
            ),
            "started" => ("server/started", None),
            "stopping" => ("server/stopping", None),
            "saving" => ("server/saving", None),
            "saved" => ("server/saved", None),
            "activity" => ("server/activity", None),
            "upgrade_started" | "upgrade_progress" | "upgrade_finished" | "upgrade_failed" => {
                let phase = match name {
                    "upgrade_started" => WorldUpgrade::Started,
                    "upgrade_progress" => WorldUpgrade::Progress(0.25),
                    "upgrade_finished" => WorldUpgrade::Finished,
                    _ => WorldUpgrade::Failed("interrupted"),
                };
                self.global
                    .management
                    .as_ref()
                    .unwrap()
                    .world_upgrade(phase);
                return Ok(());
            }
            _ => return Err(format!("unknown event {name}")),
        };
        self.global.management.as_ref().unwrap().notify(path, arg);
        Ok(())
    }

    /// 取出执行期间的通知。 / Drain the generated notifications.
    pub fn notifications(&self) -> Vec<Value> {
        self.events
            .try_iter()
            .filter_map(|e| {
                if let Event::Notification(v) = e {
                    Some(v)
                } else {
                    None
                }
            })
            .collect()
    }
    /// 取出真实设置写盘队列中的改动。 / Drain the actual property writer queue.
    pub fn property_changes(&self) -> impl Iterator<Item = (&'static str, String)> + '_ {
        self.writes.try_iter().filter_map(|event| match event {
            crate::admin::AdminMessage::StoreProperty { key, value } => Some((key, value)),
            _ => None,
        })
    }

    /// 写盘使用的快照。 / Snapshot used for persistence.
    pub fn lists(&self) -> crate::admin::AdminSnapshot {
        self.global.admin.snapshot()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_updates_validate_before_mutating_and_return_the_published_profile() {
        let mut sample = Sample::default();
        let id = crate::command::admin::offline_uuid("Alex").to_string();
        let profile = json!({"id":id,"name":"Alex"});
        assert!(
            sample
                .invoke("allowlist/add", &json!([{"name":"Alex"},false]))
                .is_err()
        );
        assert!(sample.lists().whitelist.is_empty());
        assert_eq!(sample.invoke("operators/add",&json!([{"player":{"name":"Alex"},"permissionLevel":2,"bypassesPlayerLimit":true}])).unwrap(),json!([{"player":profile,"permissionLevel":2,"bypassesPlayerLimit":true}]));
        assert!(sample.lists().bypasses_player_limit(id.parse().unwrap()));
        sample.invoke("operators/clear", &Value::Null).unwrap();
        assert_eq!(sample.notifications().len(), 2);
        assert!(sample.lists().ops.is_empty());
    }

    #[test]
    fn status_rules_save_and_stop_target_live_state() {
        let mut sample = Sample::default();
        let status = sample.invoke("server/status", &Value::Null).unwrap();
        assert_eq!(status["version"]["protocol"], 777);
        assert_eq!(
            sample
                .invoke("serversettings/difficulty/set", &json!("hard"))
                .unwrap(),
            "hard"
        );
        assert_eq!(sample.global.state().difficulty, crate::Difficulty::Hard);
        let value = json!({"key":"minecraft:keep_inventory","value":true});
        sample.invoke("gamerules/update", &value).unwrap();
        assert!(
            sample
                .global
                .rules()
                .bool(mc_bamboo_data::gamerules::KEEP_INVENTORY)
        );
        assert_eq!(sample.notifications()[0]["params"][0]["value"], true);
        sample.invoke("server/save", &json!(true)).unwrap();
        assert!(matches!(
            sample.global.save_requests[..],
            [SaveCommand::SaveAll { flush: true, .. }]
        ));
        sample.invoke("server/stop", &Value::Null).unwrap();
        assert!(sample.global.admin.stop_requested);
    }
}
