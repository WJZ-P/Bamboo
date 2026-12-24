//! Network callbacks use the borrowed reply capability, never a raw host pointer.
use bamboo_wasm::{
    ArgumentKind, CommandNode, CommandScope, Event, EventData, Manifest, PermissionSubject, Plugin,
    Registrar, Status, api, kind, priority,
};

struct Gateway {
    payload: bool,
    /// 每次登录检查先算这么多轮，像在扫一份名单。
    /// Rounds of work before each login check answers, like scanning a list.
    turns: u32,
}
impl Plugin for Gateway {
    const MANIFEST: Manifest = Manifest::new("gateway", "1.0.0").single();
    fn save_dev_state(&self) -> Vec<u8> {
        vec![u8::from(self.payload)]
    }
    fn restore_dev_state(&mut self, bytes: &[u8]) {
        self.payload = bytes == [1];
    }
    fn load(config: &str, r: &Registrar) -> Result<Self, Status> {
        r.permission_node("gate.enter", 3)?;
        r.permission_provider(17)?;
        r.command_tree_with_permissions(
            CommandScope::Sender,
            &[CommandNode {
                parent: None,
                name: "gate",
                kind: ArgumentKind::Literal,
                level: 0,
                execute: Some(7),
                suggest: None,
            }],
            &[Some("gate.enter")],
        )?;
        r.channel("bamboo:gate")?;
        for k in [
            kind::PRE_LOGIN,
            kind::SERVER_LIST_PING,
            kind::PLUGIN_MESSAGE,
        ] {
            r.event(k, priority::NORMAL, false, 0)?;
        }
        let turns = config
            .trim()
            .strip_prefix("turns = ")
            .and_then(|turns| turns.parse().ok())
            .unwrap_or(0);
        Ok(Self {
            payload: false,
            turns,
        })
    }
    fn on_permission(
        &mut self,
        p: &PermissionSubject,
        node: &str,
        user: u64,
    ) -> Result<bool, Status> {
        Ok(user == 17 && node == "gate.enter" && p.name == "Alice" && p.player == 10)
    }
    fn on_event(&mut self, e: &mut Event, _: u64) -> Result<(), Status> {
        match &e.data {
            EventData::PreLogin(p) => {
                assert_eq!(api::game_tick(), Err(Status::NO_CONTEXT));
                let mut mix = 1u64;
                for _ in 0..self.turns {
                    mix = std::hint::black_box(mix.wrapping_mul(6364136223846793005) ^ 17);
                }
                assert_ne!(p.name, "Crash");
                if p.name == "Blocked" {
                    e.deny_login("Denied by gateway")?;
                }
            }
            EventData::ServerListPing(_) => {
                let listing = if self.payload {
                    r#"{"motd":"message"}"#
                } else {
                    r#"{"motd":"ready"}"#
                };
                e.set_server_list(listing)?;
            }
            EventData::PluginMessage(m) => {
                self.payload =
                    m.channel == "bamboo:gate" && m.data == [0, 255, 1] && m.player == 10;
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
bamboo_wasm::export!(Gateway);
