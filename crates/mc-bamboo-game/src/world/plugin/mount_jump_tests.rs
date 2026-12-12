use super::super::tests::Harness;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_data::items;
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{EquipmentSlot, PlayerCommandKind},
};
use std::sync::Mutex;

struct Rider;
static JUMPS: Mutex<Vec<i32>> = Mutex::new(Vec::new());
impl Plugin for Rider {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::HORSE_JUMP, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::HorseJump(e) = event.data else {
            panic!()
        };
        assert_ne!(e.rider, 0);
        JUMPS.lock().unwrap().push(e.scale);
        assert_eq!(event.set_cancelled(true), Status::OK);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Rider, static_when = test);

#[test]
fn profession_veto_guards_only_eligible_mount_jumps() {
    let mut h = Harness::new(2);
    let id = h.join_and_settle("Ash").id;
    super::install_fixture(&mut h, bamboo_plugin_v1);
    let r = h.region();
    let horse = r.entities.spawn(Entity::by_mob_type(
        MobType::Horse,
        r.players[&id].position(),
    ));
    r.players.get_mut(&id).unwrap().riding.vehicle = Some(horse);
    let jump = PlayerCommandKind::StartRidingJump;
    crate::entity_sync::on_player_command(r, id, jump, 80);
    r.entities.with_mut(horse, |e| {
        e.with_mob(|_, mob| {
            mob.equipment
                .set(EquipmentSlot::Saddle, ItemStack::new(items::SADDLE, 1));
            mob.events.clear();
        })
    });
    for data in [0, i32::MIN, 80, i32::MAX] {
        crate::entity_sync::on_player_command(r, id, jump, data);
    }
    assert_eq!(*JUMPS.lock().unwrap(), [80, i32::MAX]);
    assert!(
        r.entities
            .get(horse)
            .unwrap()
            .kind
            .mob()
            .unwrap()
            .events
            .is_empty()
    );
}
