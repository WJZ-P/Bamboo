// 三个故障 guest 共用的部分：平时把听到的聊天回给玩家，听到自己的暗号就出故障。
// Shared by the three faulty guests: they echo chat back until their own cue arrives.
use bamboo_wasm::{Event, EventData, Manifest, Plugin, Registrar, Status, api, kind, priority};

struct Faulty;

impl Plugin for Faulty {
    const MANIFEST: Manifest = Manifest::new(ID, "1.0.0").pooled();

    fn load(_: &str, registrar: &Registrar) -> Result<Self, Status> {
        registrar.event(kind::PLAYER_CHAT, priority::NORMAL, false, 0)?;
        Ok(Self)
    }

    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        let EventData::PlayerChat(chat) = &event.data else {
            return Ok(());
        };
        if chat.text == ID {
            // 出故障之前先取消事件并发一条消息：取消位不该被采用，消息不回滚。
            // Cancel and send a message before failing: the flag must be dropped while the
            // message stays sent.
            event.set_cancelled(true);
            api::message(event.player, &format!("{ID} is about to fail"))?;
            return fail(event);
        }
        api::message(event.player, &format!("{ID} heard {}", chat.text))
    }
}

bamboo_wasm::export!(Faulty);
