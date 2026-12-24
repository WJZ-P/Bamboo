//! 测试用：只订阅聊天，给空闲测量用。 / Test fixture: subscribes to chat only, for the idle measurement.
use bamboo_wasm::{Event, Manifest, Plugin, Registrar, Status, kind, priority};

struct Quiet;

impl Plugin for Quiet {
    const MANIFEST: Manifest = Manifest::new("quiet", "1.0.0").pooled();

    fn load(_: &str, registrar: &Registrar) -> Result<Self, Status> {
        registrar.event(kind::PLAYER_CHAT, priority::NORMAL, false, 0)?;
        Ok(Self)
    }

    fn on_event(&mut self, _: &mut Event, _: u64) -> Result<(), Status> {
        Ok(())
    }
}

bamboo_wasm::export!(Quiet);
