//! 测试用：和测试世界自带的原生 `Inspection` 插件做同样的事。
//! Test fixture mirroring the native `Inspection` plugin of the test world crate.
use bamboo_wasm::{
    BlockPos, Event, EventData, Item, Manifest, Plugin, Registrar, Status, api, kind, priority,
};

const REMOTE: BlockPos = BlockPos {
    x: 408,
    y: -61,
    z: 8,
};

struct Inspection {
    diamond: i32,
}

impl Plugin for Inspection {
    const MANIFEST: Manifest = Manifest::new("inspect", "1.0.0");

    fn load(config: &str, registrar: &Registrar) -> Result<Self, Status> {
        let config = config.parse::<toml::Table>().map_err(|_| Status::INVALID)?;
        let diamond = config
            .get("diamond")
            .and_then(toml::Value::as_integer)
            .and_then(|id| i32::try_from(id).ok())
            .ok_or(Status::INVALID)?;
        registrar.event(kind::PLAYER_CHAT, priority::NORMAL, false, 0)?;
        registrar.event(kind::PLAYER_CHAT, priority::HIGH, false, 1)?;
        registrar.event(kind::USE_BLOCK, priority::NORMAL, false, 0)?;
        registrar.command("reward", 0, 0)?;
        Ok(Self { diamond })
    }

    fn on_event(&mut self, event: &mut Event, user: u64) -> Result<(), Status> {
        match &event.data {
            EventData::PlayerChat(chat) if user == 1 => {
                assert!(event.cancelled());
                let through = chat.text == "let through";
                event.set_cancelled(!through);
            }
            EventData::PlayerChat(_) => {
                let ownership = match api::read_block(0, REMOTE) {
                    Ok(_) => "owned",
                    Err(Status::NOT_OWNED) => "not owned",
                    Err(status) => return Err(status),
                };
                api::message(event.player, ownership)?;
                event.set_cancelled(true);
            }
            EventData::UseBlock(_) => event.set_cancelled(true),
            _ => {}
        }
        Ok(())
    }

    fn on_command(&mut self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        api::title(player, "Reward", "For testing")?;
        api::set_inventory_slot(
            player,
            0,
            Item {
                id: self.diamond,
                count: 3,
            },
        )
    }
}

bamboo_wasm::export!(Inspection);
