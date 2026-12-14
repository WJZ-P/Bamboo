use super::super::tests::{Harness, SPAWN_X, SPAWN_Z, frames_with_id};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_core::Hand;
use mc_bamboo_data::{items, packets::play::clientbound};
use mc_bamboo_protocol::item::ItemStack;
use std::{path::Path, sync::Mutex};

struct Swing;
static SEEN: Mutex<Vec<(u8, i32)>> = Mutex::new(Vec::new());

impl Plugin for Swing {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_ANIMATION, abi::NORMAL, false, 0)?;
        Ok(Self)
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::PlayerAnimation(e) = event.data else {
            unreachable!()
        };
        SEEN.lock().unwrap().push((e.hand, e.item));
        if e.item == items::STONE {
            assert_eq!(event.set_cancelled(true), Status::OK);
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Swing, static_when = test);

#[test]
fn punch_veto_precedes_broadcast_and_attack_reset() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let actor = h.join_and_settle("Ash");
    let other = h.join_and_settle("Birch");
    h.move_to(&actor, SPAWN_X, SPAWN_Z);
    h.move_to(&other, SPAWN_X, SPAWN_Z);
    h.tick();
    h.tick();
    other.take_frames();
    let id = actor.id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("swing", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let r = h.player_region(&actor);
    for (item, ticker, swings) in [(items::STONE, 17, 0), (items::DIRT, 0, 1)] {
        let p = r.players.get_mut(&id).unwrap();
        let slot = p.inventory.hand_slot(Hand::Main);
        p.inventory.slots[slot] = ItemStack::new(item, 1);
        p.attack_strength_ticker = 17;
        crate::entity_sync::on_punch(r, id);
        assert_eq!(r.players[&id].attack_strength_ticker, ticker);
        r.links.flush();
        assert_eq!(
            frames_with_id(&other.take_frames(), clientbound::SWING_ANIMATION).len(),
            swings
        );
    }
    crate::entity_sync::broadcast_swing(r, id, Hand::Off);
    assert_eq!(*SEEN.lock().unwrap(), [(0, items::STONE), (0, items::DIRT)]);
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
