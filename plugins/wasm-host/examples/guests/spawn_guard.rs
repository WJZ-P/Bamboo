//! 出生点保护、死亡广播和跨岛回城，和原生示例 `spawn_guard` 行为相同。
//! Spawn protection, death announcements and return travel, matching the native
//! `spawn_guard`.
use bamboo_wasm::{
    BlockPos, Event, EventData, Location, Manifest, Plugin, Registrar, Status, api, kind, priority,
};

const SPAWN: Location = Location {
    dimension: 0,
    x: 8.5,
    y: 64.0,
    z: 8.5,
};

fn protected(dimension: u64, pos: BlockPos) -> bool {
    dimension == SPAWN.dimension
        && (0..=15).contains(&pos.x)
        && (-64..=128).contains(&pos.y)
        && (0..=15).contains(&pos.z)
}

struct SpawnGuard;

impl Plugin for SpawnGuard {
    const MANIFEST: Manifest = Manifest::new("spawn_guard", "1.0.0")
        .name("Spawn Guard")
        .pooled();

    fn load(_: &str, registrar: &Registrar) -> Result<Self, Status> {
        for kind in [
            kind::BLOCK_BREAK,
            kind::BLOCK_PLACE,
            kind::USE_BLOCK,
            kind::USE_AIR,
            kind::USE_ENTITY,
            kind::BUCKET_FILL,
            kind::BUCKET_EMPTY,
        ] {
            registrar.event(kind, priority::NORMAL, true, 0)?;
        }
        registrar.event(kind::PLAYER_DEATH, priority::NORMAL, false, 0)?;
        registrar.command("spawn", 0, 0)?;
        Ok(Self)
    }

    fn on_event(&mut self, event: &mut Event, _: u64) -> Result<(), Status> {
        let (dimension, pos) = match &event.data {
            EventData::BlockBreak(e) => (e.dimension, e.pos),
            EventData::BlockPlace(e) => (e.dimension, e.pos),
            EventData::UseBlock(e) => (e.dimension, e.pos),
            EventData::UseAir(e) => (e.dimension, e.pos),
            EventData::UseEntity(e) => (e.dimension, e.pos),
            EventData::BucketFill(e) => (e.dimension, e.pos),
            EventData::BucketEmpty(e) => (e.dimension, e.pos),
            EventData::PlayerDeath(_) => {
                let name = api::player_name(event.player)?;
                return api::message(0, &format!("{name} died."));
            }
            _ => return Ok(()),
        };
        if protected(dimension, pos) {
            event.set_cancelled(true);
            api::message(event.player, "Spawn is protected.")?;
        }
        Ok(())
    }

    fn on_command(&mut self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        if player != 0 {
            api::request_teleport(player, SPAWN, 0.0, 0.0, 0)?;
        }
        Ok(())
    }

    fn on_task(&mut self, player: u64, _: u64) -> Result<(), Status> {
        api::message(player, "Arrived at spawn.")
    }
}

bamboo_wasm::export!(SpawnGuard);
