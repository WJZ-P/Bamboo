use super::super::tests::Harness;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_protocol::{item::ItemStack, packet::play::PlayRequest};
use std::sync::Mutex;

struct Grants;
const ROOT: &str = "minecraft:story/root";
static ORDER: Mutex<Vec<u16>> = Mutex::new(Vec::new());
impl Plugin for Grants {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::ADVANCEMENT_CRITERION, abi::NORMAL, false, 0)?;
        reg.event(abi::ADVANCEMENT_DONE, abi::NORMAL, false, 0)?;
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
            EventData::AdvancementCriterion(ROOT, name) => {
                assert_eq!(name, "crafting_table");
                let mut order = ORDER.lock().unwrap();
                if order.is_empty() {
                    assert_eq!(event.set_cancelled(true), Status::OK);
                }
                order.push(abi::ADVANCEMENT_CRITERION);
            }
            EventData::AdvancementDone(ROOT) => {
                assert_eq!(event.set_cancelled(true), Status::INVALID);
                ORDER.lock().unwrap().push(abi::ADVANCEMENT_DONE);
            }
            _ => {}
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Grants, static_when = test);

#[test]
fn criterion_veto_keeps_listener_and_completion_only_notifies_on_transition() {
    let mut h = Harness::new(2);
    let c = h.join_and_settle("Ash");
    super::install_fixture(&mut h, bamboo_plugin_v1);
    let id = c.id;
    let idx = h
        .region()
        .global
        .data
        .advancements
        .tree()
        .index(ROOT)
        .unwrap();
    let done = |h: &Harness| {
        h.player(&c)
            .advancements
            .progress
            .get(&idx)
            .is_some_and(|p| p.is_done())
    };
    let p = h.region().players.get_mut(&id).unwrap();
    p.permission_level = 2;
    p.inventory.slots[36] = ItemStack::new(mc_bamboo_data::items::CRAFTING_TABLE, 1);
    crate::inventory_triggers::broadcast(h.region(), id);
    assert!(!done(&h));
    h.region().players.get_mut(&id).unwrap().inventory.slots[36].count = 2;
    crate::inventory_triggers::broadcast(h.region(), id);
    assert!(done(&h));
    h.region().players.get_mut(&id).unwrap().inventory.slots[36] = ItemStack::empty();
    for action in ["grant", "revoke", "grant", "grant"] {
        h.request(
            &c,
            PlayRequest::ChatCommand {
                command: format!("advancement {action} @s only {ROOT} crafting_table"),
                signed: None,
            },
        );
        h.tick();
        assert_eq!(done(&h), action == "grant");
    }
    assert_eq!(*ORDER.lock().unwrap(), [137, 137, 138, 137, 138]);
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
