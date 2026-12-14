use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_protocol::packet::play::{
    ABILITY_FLAG_FLYING, GameMode, INPUT_FLAG_SHIFT, PlayerCommandKind,
};
use std::{path::Path, sync::Mutex};

use super::super::tests::Harness;

/// 不许潜行、飞行和交换主副手，疾跑放行；记下每次 (切换的是什么, 新状态)，交换主副手记成
/// `(SWAP, 主手数量)`。
///
/// Refuses sneaking, flight and hand swaps, allows sprinting; records (toggle, new state), a
/// swap as `(SWAP, main hand count)`.
struct Drill;
static SEEN: Mutex<Vec<(u8, u8)>> = Mutex::new(Vec::new());
const SWAP: u8 = 0xff;

impl Plugin for Drill {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_TOGGLE, abi::NORMAL, false, 0)?;
        reg.event(abi::PLAYER_SWAP_HANDS, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        match event.data {
            EventData::PlayerToggle(toggle) => {
                SEEN.lock().unwrap().push((toggle.toggle, toggle.state));
                if toggle.toggle != abi::TOGGLE_SPRINT {
                    assert_eq!(event.set_cancelled(true), Status::OK);
                }
            }
            EventData::PlayerSwapHands(swap) => {
                assert_eq!(swap.off_hand, 0);
                SEEN.lock().unwrap().push((SWAP, swap.main_count as u8));
                assert_eq!(event.set_cancelled(true), Status::OK);
            }
            _ => {}
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Drill, static_when = test);

/// 真插件挡住潜行和飞行：服务端状态不变；疾跑放行。状态没变的包不触发事件。
///
/// A real plugin blocks sneaking and flight, leaving the server state alone, and lets
/// sprinting through. Packets that change nothing fire nothing.
#[test]
fn a_real_plugin_hears_and_refuses_toggles() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let client = h.join_and_settle("Cadet");
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("drill", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let id = client.id;
    let region = h.region();
    region.players.get_mut(&id).expect("player").game_mode = GameMode::Creative;

    crate::entity_sync::on_player_input(region, id, INPUT_FLAG_SHIFT);
    // 没按潜行键：状态本来就是关，不触发。 / Shift released: already off, nothing fires.
    crate::entity_sync::on_player_input(region, id, 0);
    crate::entity_sync::on_player_command(region, id, PlayerCommandKind::StartSprinting, 0);
    crate::entity_sync::on_player_command(region, id, PlayerCommandKind::StartSprinting, 0);
    crate::entity_sync::on_player_abilities(region, id, ABILITY_FLAG_FLYING);
    let player = region.players.get_mut(&id).expect("player");
    let main = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
    player.inventory.slots[main] =
        mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::STICK, 3);
    crate::inventory::swap_hands(region, id);

    let player = region.players.get(&id).expect("player");
    assert!(!player.sync.shift_key_down);
    assert!(player.sync.is_sprinting());
    assert!(!player.sync.flying);
    assert_eq!(player.inventory.held(mc_bamboo_core::Hand::Main).count, 3);
    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    assert_eq!(
        seen,
        vec![
            (abi::TOGGLE_SNEAK, 1),
            (abi::TOGGLE_SPRINT, 1),
            (abi::TOGGLE_FLIGHT, 1),
            (SWAP, 3),
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
