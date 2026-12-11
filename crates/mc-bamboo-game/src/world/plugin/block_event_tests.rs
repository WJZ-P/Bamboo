use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::BlockState;
use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
use mc_bamboo_data::blocks;
use std::{path::Path, sync::Mutex};

use super::super::tests::Harness;

/// x 小于零的一侧受保护：爆炸只留 x ≥ 0 的格，树叶不消失。监听里读方块可以，写方块不行。
/// Cells with negative x are protected: blasts keep only x ≥ 0, leaves never decay.
struct Guard(Api);
static SEEN: Mutex<Vec<(u16, bool)>> = Mutex::new(Vec::new());

impl Plugin for Guard {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [abi::BLOCK_EXPLODE, abi::LEAVES_DECAY] {
            reg.event(kind, abi::NORMAL, false, 0)?;
            reg.monitor(kind, false, 0)?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::BlockExplode(blast) => {
                assert_eq!(blast.source, 0);
                assert_eq!(blast.source_type, -1);
                let cells = self.0.exploded_blocks()?;
                assert!(!cells.is_empty());
                // 列表里也有空气格（官方射线不挑方块），读中心那格泥土。
                // The list also holds air cells; read the dirt at the centre.
                let dirt = self.0.find_block("minecraft:dirt")?;
                let at = abi::BlockPos { x: 0, y: 80, z: 0 };
                let dim = blast.location.dimension;
                assert_eq!(self.0.read_block(dim, at)?, dirt);
                assert_eq!(self.0.write_block(dim, at, 0), Err(Status::UNAVAILABLE));
                self.0.retain_exploded_blocks(|cell| cell.x >= 0)?;
                assert!(self.0.exploded_blocks()?.iter().all(|cell| cell.x >= 0));
            }
            EventData::LeavesDecay(leaves) if leaves.pos.x < 0 => {
                event.set_cancelled(true);
            }
            _ => {}
        }
        Ok(())
    }
    fn on_monitor(&self, event: &Event<'_>, _: u64) -> Result<(), Status> {
        let kind = match event.data {
            EventData::BlockExplode(_) => {
                // 观察监听器读到的是收窄后的列表，改不了。
                // Monitors read the narrowed list and cannot change it.
                let cells = self.0.exploded_blocks()?;
                assert!(cells.iter().all(|cell| cell.x >= 0));
                self.0.set_exploded_blocks(&[])?;
                abi::BLOCK_EXPLODE
            }
            EventData::LeavesDecay(_) => abi::LEAVES_DECAY,
            _ => return Ok(()),
        };
        SEEN.lock().unwrap().push((kind, event.cancelled()));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Guard, static_when = test);

#[test]
fn a_guard_trims_explosions_and_keeps_leaves_on_its_side() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("guard", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    h.ensure_loaded(&[
        ChunkPos::new(-1, -1),
        ChunkPos::new(-1, 0),
        ChunkPos::new(0, -1),
        ChunkPos::new(0, 0),
    ]);
    let region = h.region();
    let center = BlockPos::new(0, 80, 0);
    for x in -2..=2 {
        for y in -2..=2 {
            for z in -2..=2 {
                region
                    .chunks
                    .set_block(center.offset(x, y, z), blocks::DIRT);
            }
        }
    }
    let leaves = |x| BlockPos::new(x, 100, 5);
    let decaying = BlockState(blocks::OAK_LEAVES).with(mc_bamboo_blocks::state::DISTANCE, 7);
    for x in [-3, 3] {
        region.chunks.set_block(leaves(x), decaying.0);
    }
    {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.explode_respawn_pillar(Vec3::new(0.5, 80.5, 0.5));
        for x in [-3, 3] {
            decaying.random_tick(&mut world, leaves(x));
        }
    }
    let block = |region: &mut crate::region::Region, pos| region.chunks.block(pos);
    let mut broken_right = 0;
    for x in -2..=2 {
        for y in -2..=2 {
            for z in -2..=2 {
                let air = block(region, center.offset(x, y, z)) == Some(0);
                if x < 0 {
                    assert!(!air, "protected cell {x} {y} {z} was blown up");
                } else {
                    broken_right += usize::from(air);
                }
            }
        }
    }
    assert!(broken_right > 0);
    assert_eq!(block(region, leaves(-3)), Some(decaying.0));
    assert_eq!(block(region, leaves(3)), Some(0));
    assert_eq!(
        std::mem::take(&mut *SEEN.lock().unwrap()),
        [
            (abi::BLOCK_EXPLODE, false),
            (abi::LEAVES_DECAY, true),
            (abi::LEAVES_DECAY, false),
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
