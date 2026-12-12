//! 管理协议的内存世界。 / In-memory management fixture.

use super::*;
use std::sync::mpsc;

/// 复用正式的管理方法和名单状态。 / Exercise live management calls and admin state.
pub struct Sample {
    global: Global,
    region: Region,
    events: mpsc::Receiver<Event>,
}

impl Default for Sample {
    fn default() -> Self {
        let mut global = Global::default();
        let region = Region::new(10, 20, false);
        let (send, events) = mpsc::channel();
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
        }
    }
}

impl Sample {
    /// 执行一条管理请求。 / Execute a management request.
    pub fn invoke(&mut self, method: &str, arg: &Value) -> Response {
        call(&mut self.global, &mut self.region, method, arg)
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
