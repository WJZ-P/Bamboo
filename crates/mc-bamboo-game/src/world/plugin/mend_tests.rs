use super::super::tests::Harness;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{durability::damage_of, entity::Entity};
use mc_bamboo_core::Hand;
use mc_bamboo_data::{items, registries::data_component_type as kinds};
use mc_bamboo_loot::enchantment_id;
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, PatchEntry},
    item::ItemStack,
};
use std::{path::Path, sync::Mutex};

struct Mend(Api);
static SEEN: Mutex<Vec<(abi::Handle, i32, i32)>> = Mutex::new(Vec::new());

impl Plugin for Mend {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PLAYER_ITEM_MEND, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::PlayerItemMend(e) = event.data else {
            unreachable!()
        };
        assert_eq!((e.slot, e.item), (1, items::DIAMOND_SWORD));
        assert_eq!(self.0.event_amount()?, e.original);
        assert_eq!(
            self.0.set_event_amount(e.original + 1),
            Err(Status::INVALID)
        );
        SEEN.lock().unwrap().push((e.orb, e.experience, e.original));
        match e.experience {
            7 => assert_eq!(event.set_cancelled(true), Status::OK),
            5 => self.0.set_event_amount(3)?,
            1 => self.0.set_event_amount(1)?,
            _ => (),
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Mend, static_when = test);

#[test]
fn mending_charges_the_actual_repair_and_returns_the_balance_once() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let client = h.join_and_settle("Mender");
    let id = client.id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("mend", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let r = h.region();
    let p = r.players.get_mut(&id).unwrap();
    let at = p.position();
    let slot = p.inventory.hand_slot(Hand::Off);
    let mut patch = ComponentPatch::new();
    patch.put(kinds::DAMAGE, PatchEntry::Set(ComponentValue::Damage(100)));
    patch.put(
        kinds::ENCHANTMENTS,
        PatchEntry::Set(ComponentValue::Enchantments(vec![(
            enchantment_id("minecraft:mending").unwrap(),
            1,
        )])),
    );
    let (added, removed) = patch.to_opaque();
    p.inventory.slots[slot] = ItemStack {
        added,
        removed,
        ..ItemStack::new(items::DIAMOND_SWORD, 1)
    };
    let mut expected = Vec::new();
    for (value, original, damage, total) in [
        (7, 14, 100, 7),
        (5, 10, 97, 11),
        (1, 2, 96, 12),
        (50, 96, 0, 14),
        (3, 0, 0, 17),
    ] {
        r.players.get_mut(&id).unwrap().take_xp_delay = 0;
        let orb = r.entities.spawn(Entity::experience_orb(at, value));
        crate::experience_pickup::pickup_orb(r, id, orb);
        let p = &r.players[&id];
        assert_eq!(damage_of(&p.inventory.slots[slot]).unwrap_or(0), damage);
        assert_eq!(p.experience.total, total);
        if original > 0 {
            expected.push((
                crate::plugin::handle(crate::inbound::PlayerId(orb)),
                value,
                original,
            ));
        }
        assert_eq!(*SEEN.lock().unwrap(), expected);
    }
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
