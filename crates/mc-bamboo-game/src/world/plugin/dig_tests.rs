use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::packet::play::{GameMode, PlayerActionKind};
use std::{path::Path, sync::Mutex};

use super::super::tests::Harness;

/// 石头一敲就碎，泥土挖不动，原木照常挖；记下每次放弃。
/// Stone breaks at the first hit, dirt cannot be dug, logs dig as usual; aborts are recorded.
struct Foreman(Api);
/// (事件, 方块, 官方是否当场挖掉) / (event, block, vanilla instant break).
static SEEN: Mutex<Vec<(u16, u32, u8)>> = Mutex::new(Vec::new());

impl Plugin for Foreman {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::BLOCK_DAMAGE, abi::NORMAL, false, 0)?;
        reg.event(abi::BLOCK_DAMAGE_ABORT, abi::NORMAL, false, 0)?;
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
            EventData::BlockDamage(dig) => {
                let block = dig.state as u32;
                SEEN.lock()
                    .unwrap()
                    .push((abi::BLOCK_DAMAGE, block, dig.insta_break));
                assert_eq!(self.0.event_amount()?, i32::from(dig.insta_break));
                assert_eq!(self.0.set_event_amount(2), Err(Status::INVALID));
                if block == blocks::STONE {
                    self.0.set_event_amount(1)?;
                } else if block == blocks::DIRT {
                    event.set_cancelled(true);
                }
            }
            EventData::BlockDamageAbort(abort) => {
                let block = abort.state as u32;
                assert_eq!(event.set_cancelled(true), Status::INVALID);
                SEEN.lock()
                    .unwrap()
                    .push((abi::BLOCK_DAMAGE_ABORT, block, 0));
            }
            _ => {}
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Foreman, static_when = test);

/// 真插件经桥处理玩家开始挖和放弃挖：石头当场挖掉，泥土拒绝后原样留着，原木挖到一半放弃时
/// 收到放弃事件。
///
/// A real plugin handles a player starting and aborting a dig: stone breaks at once, refused
/// dirt stays, and aborting a log reaches the abort event.
#[test]
fn a_real_plugin_shapes_digging() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let client = h.join_and_settle("Digger");
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("foreman", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    // 玩家站在 (8.5, -60, 8.5)，这一格在东边，够得着。
    // The player stands at (8.5, -60, 8.5); this cell is east and within reach.
    let at = BlockPos::new(11, -60, 8);
    let region = h.region();
    region
        .players
        .get_mut(&client.id)
        .expect("player")
        .game_mode = GameMode::Survival;
    let dig = |region: &mut crate::region::Region, action| {
        crate::interaction::mining::handle_block_break_action(
            region,
            client.id,
            action,
            at,
            Direction::Up,
        );
    };

    region.chunks.set_block(at, blocks::STONE);
    dig(region, PlayerActionKind::StartDestroyBlock);
    assert_eq!(region.chunks.block(at), Some(blocks::AIR));

    region.chunks.set_block(at, blocks::DIRT);
    dig(region, PlayerActionKind::StartDestroyBlock);
    assert_eq!(region.chunks.block(at), Some(blocks::DIRT));

    region.chunks.set_block(at, blocks::OAK_LOG);
    dig(region, PlayerActionKind::StartDestroyBlock);
    assert_eq!(region.chunks.block(at), Some(blocks::OAK_LOG));
    dig(region, PlayerActionKind::AbortDestroyBlock);

    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    assert_eq!(
        seen,
        vec![
            (abi::BLOCK_DAMAGE, blocks::STONE, 0),
            (abi::BLOCK_DAMAGE, blocks::DIRT, 0),
            (abi::BLOCK_DAMAGE, blocks::OAK_LOG, 0),
            (abi::BLOCK_DAMAGE_ABORT, blocks::OAK_LOG, 0),
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
