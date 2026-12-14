use super::super::tests::Harness;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_data::items;
use mc_bamboo_protocol::{item::ItemStack, packet::play::GameMode};
use std::{path::Path, sync::Mutex};

struct Filter;
static SEEN: Mutex<Vec<(i32, i32, i32)>> = Mutex::new(Vec::new());

impl Plugin for Filter {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::INVENTORY_CREATIVE, abi::NORMAL, false, 0)?;
        reg.event(abi::ITEM_DROP, abi::NORMAL, false, 0)?;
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
            EventData::InventoryCreative(e) => {
                SEEN.lock().unwrap().push((e.slot, e.item, e.count));
                if e.item == items::STONE {
                    assert_eq!(event.set_cancelled(true), Status::OK);
                }
            }
            EventData::ItemDrop(e) => {
                SEEN.lock().unwrap().push((0, e.item, e.count));
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Filter, static_when = test);

#[test]
fn creative_inventory_checks_slots_counts_and_throttle_before_dispatch() {
    use crate::inventory::on_set_creative_mode_slot as set;
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let id = h.join_and_settle("Ash").id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("filter", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let region = h.region();
    let stone = || ItemStack::new(items::STONE, 64);
    region.players.get_mut(&id).unwrap().game_mode = GameMode::Survival;
    set(region, id, 1, stone());
    let p = region.players.get_mut(&id).unwrap();
    p.game_mode = GameMode::Creative;
    p.inventory.slots[45] = ItemStack::new(items::APPLE, 1);
    let state = p.inventory.state_id();
    for slot in [0, 46, i16::MAX] {
        set(region, id, slot, stone());
    }
    set(region, id, 45, ItemStack::new(items::STONE, 65));
    set(region, id, -1, ItemStack::empty());
    region.players.get_mut(&id).unwrap().drop_spam = 1480;
    set(region, id, -1, stone());
    region.players.get_mut(&id).unwrap().drop_spam = 0;
    assert!(SEEN.lock().unwrap().is_empty());
    set(region, id, 45, stone());
    let inventory = &region.players[&id].inventory;
    assert_eq!(inventory.slots[45].item, items::APPLE);
    assert_eq!(inventory.state_id(), state + 1);
    set(region, id, 45, ItemStack::empty());
    assert!(region.players[&id].inventory.slots[45].is_empty());
    set(region, id, 1, ItemStack::new(items::DIRT, 2));
    assert_eq!(
        region.players[&id].inventory.slots[1],
        ItemStack::new(items::DIRT, 2)
    );
    set(region, id, i16::MIN, stone());
    assert_eq!(region.players[&id].drop_spam, 0);
    set(region, id, -1, ItemStack::new(items::DIRT, 3));
    assert_eq!(region.players[&id].drop_spam, 20);
    assert_eq!(
        *SEEN.lock().unwrap(),
        [
            (45, items::STONE, 64),
            (45, 0, 0),
            (1, items::DIRT, 2),
            (i32::from(i16::MIN), items::STONE, 64),
            (-1, items::DIRT, 3),
            (0, items::DIRT, 3)
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
