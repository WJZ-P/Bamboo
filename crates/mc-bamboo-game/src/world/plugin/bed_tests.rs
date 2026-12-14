use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_core::BlockPos;
use std::{path::Path, sync::Mutex};

use super::super::tests::Harness;

/// 记下每次下床的 (床头, 是否立即叫醒)。
/// Records each bed leave as (bed head, woken immediately).
struct Innkeeper;
static SEEN: Mutex<Vec<(BlockPos, u8)>> = Mutex::new(Vec::new());

impl Plugin for Innkeeper {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_BED_LEAVE, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::PlayerBedLeave(leave) = event.data {
            assert_eq!(event.set_cancelled(true), Status::INVALID);
            SEEN.lock().unwrap().push((
                BlockPos::new(leave.pos.x, leave.pos.y, leave.pos.z),
                leave.forced,
            ));
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Innkeeper, static_when = test);

/// 真插件收到下床通知：自己起床时 `forced` 是 0，强制叫醒时是 1；不睡觉的玩家不触发。
///
/// A real plugin hears bed leaves: 0 for getting up, 1 for a forced wake; an awake player
/// triggers nothing.
#[test]
fn a_real_plugin_hears_players_leave_bed() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let client = h.join_and_settle("Sleeper");
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("innkeeper", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let bed = BlockPos::new(9, -60, 9);
    let region = h.region();
    let lie_down = |region: &mut crate::region::Region| {
        region.players.get_mut(&client.id).expect("player").sleep = Some(crate::sleep::Sleeping {
            pos: bed,
            counter: 0,
        });
    };

    lie_down(region);
    assert!(crate::sleep::wake(region, client.id, false));
    lie_down(region);
    crate::sleep::force_wake(region, client.id);
    assert!(!crate::sleep::wake(region, client.id, true));

    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    assert_eq!(seen, vec![(bed, 0), (bed, 1)]);
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
