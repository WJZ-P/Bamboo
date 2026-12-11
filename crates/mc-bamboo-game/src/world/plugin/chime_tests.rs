use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{
    BlockState,
    behaviour::attached::bell::{Ringer, ring},
    entity::EntityKind,
};
use mc_bamboo_core::{BlockPos, ChunkPos};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::item::ItemStack;
use std::{path::Path, sync::Mutex};

use super::super::tests::Harness;

/// 拒绝钟响，把方块经验改成 3。 / Refuses bells and rewrites block experience to 3.
struct Hush(Api);
/// (事件, 格, 官方数值) / (event, cell, vanilla amount).
static SEEN: Mutex<Vec<(u16, [i32; 3], i32)>> = Mutex::new(Vec::new());

impl Plugin for Hush {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::BELL_RING, abi::NORMAL, false, 0)?;
        reg.event(abi::BLOCK_EXP, abi::NORMAL, false, 0)?;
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
            EventData::BellRing(bell) => {
                assert_eq!(event.set_cancelled(true), Status::OK);
                SEEN.lock().unwrap().push((
                    abi::BELL_RING,
                    cell(bell.pos),
                    i32::from(bell.direction),
                ));
            }
            EventData::BlockExp(exp) => {
                // 不可取消的事件拒绝设取消位。 / A non-cancellable event refuses the cancel bit.
                assert_eq!(event.set_cancelled(true), Status::INVALID);
                assert_eq!(self.0.event_amount()?, exp.experience);
                self.0.set_event_amount(3)?;
                SEEN.lock()
                    .unwrap()
                    .push((abi::BLOCK_EXP, cell(exp.pos), exp.experience));
            }
            _ => {}
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Hush, static_when = test);

fn cell(pos: abi::BlockPos) -> [i32; 3] {
    [pos.x, pos.y, pos.z]
}

/// 真插件经桥拿到钟和方块经验事件：钟不响，刷怪笼只掉 3 点经验。
/// A real plugin gets the bell and block experience events through the bridge: the bell stays
/// silent and the spawner drops just 3 experience.
#[test]
fn a_real_plugin_hushes_bells_and_trims_experience() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("hush", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    h.ensure_loaded(&[ChunkPos::new(0, 0)]);
    let bell = BlockPos::new(3, 80, 3);
    let spawner = BlockPos::new(8, 80, 8);
    let region = h.region();
    region.chunks.set_block(bell, blocks::BELL);
    let rang = {
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        ring(&mut world, bell, None, Ringer::default());
        let rang = !world.drain_effects().is_empty();
        world.spawn_after_break(
            BlockState(blocks::SPAWNER),
            spawner,
            &ItemStack::empty(),
            true,
        );
        rang
    };
    let orbs: i32 = region
        .entities
        .iter()
        .filter_map(|entity| match entity.kind {
            EntityKind::ExperienceOrb(orb) => Some(orb.value * orb.count),
            _ => None,
        })
        .sum();
    assert!(!rang);
    assert_eq!(orbs, 3);
    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    assert_eq!(seen.len(), 2, "{seen:?}");
    let at = |p: BlockPos| [p.x, p.y, p.z];
    // 地面上的钟默认朝北（`Direction` 编号 2）。 / A floor bell faces north (direction id 2).
    assert_eq!(seen[0], (abi::BELL_RING, at(bell), 2));
    assert_eq!((seen[1].0, seen[1].1), (abi::BLOCK_EXP, at(spawner)));
    assert!(seen[1].2 >= 15, "{seen:?}");
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
