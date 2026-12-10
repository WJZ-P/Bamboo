//! 出生点保护、死亡广播和跨岛回城。 / Spawn protection, death announcements and return travel.
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};

const SPAWN: abi::Location = abi::Location {
    dimension: 0,
    x: 8.5,
    y: 64.0,
    z: 8.5,
};
fn protected(dim: u64, pos: abi::BlockPos) -> bool {
    dim == SPAWN.dimension
        && (0..=15).contains(&pos.x)
        && (-64..=128).contains(&pos.y)
        && (0..=15).contains(&pos.z)
}

struct SpawnGuard(Api);
impl Plugin for SpawnGuard {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::BLOCK_BREAK,
            abi::BLOCK_PLACE,
            abi::USE_BLOCK,
            abi::USE_AIR,
            abi::USE_ENTITY,
            abi::BUCKET_FILL,
            abi::BUCKET_EMPTY,
        ] {
            reg.event(kind, abi::NORMAL, true, 0)?;
        }
        reg.event(abi::PLAYER_DEATH, abi::NORMAL, false, 0)?;
        reg.command("spawn", 0, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let (dim, pos) = match event.data {
            EventData::Break(dim, pos, _) | EventData::Place(dim, pos, _, _) => (dim, pos),
            EventData::UseBlock(e) => (e.dimension, e.pos),
            EventData::UseAir(e) => (e.dimension, e.pos),
            EventData::UseEntity(e) => (e.dimension, e.pos),
            EventData::BucketFill(e) => (e.dimension, e.pos),
            EventData::BucketEmpty(e) => (e.dimension, e.pos),
            EventData::PlayerDeath(_) => {
                return self
                    .0
                    .message(0, &format!("{} died.", self.0.player_name(event.player)?));
            }
            _ => return Ok(()),
        };
        if protected(dim, pos) {
            event.set_cancelled(true);
            self.0.message(event.player, "Spawn is protected.")?;
        }
        Ok(())
    }
    fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        if player != 0 {
            self.0.request_teleport(player, SPAWN, 0.0, 0.0, 0)?;
        }
        Ok(())
    }
    fn on_task(&self, player: u64, _: u64) -> Result<(), Status> {
        self.0.message(player, "Arrived at spawn.")
    }
}
bamboo_plugin::export_plugin!(SpawnGuard, static_when = feature = "static-registration");
