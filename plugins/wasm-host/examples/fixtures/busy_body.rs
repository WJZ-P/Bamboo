// 取实例测量用：每次右键方块都做一小段计算、调一次宿主，再取消这次交互。
// For the borrowing measurement: every block use does a little work, calls the host once
// and cancels the interaction.
use bamboo_wasm::{Event, EventData, Manifest, Plugin, Registrar, Status, api, kind, priority};

struct Busy {
    turns: u32,
    seen: u64,
}

impl Plugin for Busy {
    const MANIFEST: Manifest = MANIFEST;

    fn load(config: &str, registrar: &Registrar) -> Result<Self, Status> {
        let turns = config
            .trim()
            .strip_prefix("turns = ")
            .and_then(|turns| turns.parse().ok())
            .unwrap_or(0);
        registrar.event(kind::USE_BLOCK, priority::NORMAL, false, 0)?;
        Ok(Self { turns, seen: 0 })
    }

    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        if let EventData::UseBlock(_) = &event.data {
            let mut mix = self.seen;
            for _ in 0..self.turns {
                mix = std::hint::black_box(mix.wrapping_mul(6364136223846793005).rotate_left(11) ^ 17);
            }
            self.seen = mix.wrapping_add(api::game_tick()? as u64);
            event.set_cancelled(true);
        }
        Ok(())
    }
}

bamboo_wasm::export!(Busy);
