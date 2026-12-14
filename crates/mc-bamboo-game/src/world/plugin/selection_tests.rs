use super::super::tests::{Harness, frames_with_id};
use crate::menu::station;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{blocks, items, packets::play::clientbound};
use mc_bamboo_protocol::item::ItemStack;
use std::{path::Path, sync::Mutex};

struct Selection;
static SEEN: Mutex<Vec<(u16, i32)>> = Mutex::new(Vec::new());
impl Plugin for Selection {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::STONECUTTER_SELECT, abi::NORMAL, false, 0)?;
        reg.event(abi::LOOM_SELECT, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let choice = match event.data {
            EventData::StonecutterSelect(e) => {
                assert_eq!(e.item, items::STONE);
                assert!(unsafe { e.recipe.as_str() }.unwrap().contains("stone"));
                (abi::STONECUTTER_SELECT, e.index)
            }
            EventData::LoomSelect(e) => {
                assert_eq!((e.banner, e.dye), (items::WHITE_BANNER, items::WHITE_DYE));
                assert!(e.pattern >= 0);
                (abi::LOOM_SELECT, e.index)
            }
            _ => unreachable!(),
        };
        SEEN.lock().unwrap().push(choice);
        assert_eq!(event.set_cancelled(choice.1 == 1), Status::OK);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Selection, static_when = test);

#[test]
fn only_valid_workstation_choices_can_replace_the_preview() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let client = h.join_and_settle("Maple");
    let id = client.id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("selection", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let pos = BlockPos::containing(h.player(&client).position()).offset(1, 0, 0);
    for (block, kind, result) in [
        (blocks::STONECUTTER, abi::STONECUTTER_SELECT, 1),
        (blocks::LOOM, abi::LOOM_SELECT, 3),
    ] {
        let r = h.region();
        r.chunks.set_block(pos, block);
        assert!(station::try_open(r, id, pos));
        let menu = r.menus.get_mut(&id).unwrap();
        let container = menu.container_id;
        let table = menu.station.as_mut().unwrap();
        if block == blocks::STONECUTTER {
            table.set_slot(0, ItemStack::new(items::STONE, 2));
        } else {
            table.set_slot(0, ItemStack::new(items::WHITE_BANNER, 2));
            table.set_slot(1, ItemStack::new(items::WHITE_DYE, 2));
        }
        for button in [i32::MIN, i32::MAX, 0, 0] {
            station::on_button(r, id, container, button);
        }
        let preview = r.menus[&id].station.as_ref().unwrap().slot_item(result);
        assert!(!preview.is_empty());
        h.tick();
        client.take_frames();
        let r = h.region();
        station::on_button(r, id, container, 1);
        assert_eq!(
            r.menus[&id].station.as_ref().unwrap().slot_item(result),
            preview
        );
        let mut expected = vec![(kind, 0)];
        if block == blocks::LOOM {
            expected.push((kind, 0));
        }
        expected.push((kind, 1));
        assert_eq!(std::mem::take(&mut *SEEN.lock().unwrap()), expected);
        h.tick();
        let frames = client.take_frames();
        let updates = frames_with_id(&frames, clientbound::CONTAINER_SET_DATA);
        assert_eq!(
            updates.last().unwrap().body.as_slice(),
            &[container as u8, 0, 0, 0, 0]
        );
        assert_eq!(updates.len(), 1);
        assert_eq!(
            frames_with_id(&frames, clientbound::CONTAINER_SET_CONTENT).len(),
            1
        );
    }
}
