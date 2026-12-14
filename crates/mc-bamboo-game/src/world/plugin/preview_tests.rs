use super::super::tests::Harness;
use crate::menu::{self, station};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{blocks, items, registries::menu as types};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ContainerInput, HashedStack},
};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

struct Previews;
static SEEN: Mutex<Vec<(i32, i32, i32)>> = Mutex::new(Vec::new());
impl Plugin for Previews {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::PREPARE_RESULT, abi::NORMAL, false, 0)?;
        reg.event(abi::PREPARE_ENCHANT, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::PrepareEnchant(e) = event.data {
            assert_eq!([e.cost_0, e.cost_1, e.cost_2], [2, 5, 3]);
            assert!(e.clue_0 >= 0 && e.level_0 >= 1);
            SEEN.lock()
                .unwrap()
                .push((types::ENCHANTMENT, e.cost_0, e.item));
            assert_eq!(
                event.set_cancelled(e.item == items::DIAMOND_SWORD),
                Status::OK
            );
            return Ok(());
        }
        let EventData::PrepareResult(e) = event.data else {
            unreachable!()
        };
        match e.menu_type {
            types::CARTOGRAPHY_TABLE => {
                assert_eq!((e.map_id, e.item), (0, items::FILLED_MAP));
                assert_eq!(e.count, if e.addition == items::MAP { 2 } else { 1 });
            }
            types::CRAFTING => {
                assert_eq!(unsafe { e.recipe.as_str() }, Some("minecraft:oak_planks"));
                assert_eq!(e.count, 4);
            }
            types::SMITHING => assert!(unsafe { e.recipe.as_str() }.unwrap().contains("trim")),
            types::ANVIL => assert_eq!(e.cost, 1),
            types::GRINDSTONE => assert_eq!(e.count, 1),
            _ => unreachable!(),
        }
        SEEN.lock().unwrap().push((e.menu_type, e.slot, e.item));
        assert_eq!(event.set_cancelled(e.addition != items::MAP), Status::OK);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Previews, static_when = test);

#[test]
fn cancelled_previews_keep_inputs_without_exposing_the_result() {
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
            .register("previews", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let pos = BlockPos::containing(h.player(&client).position()).offset(1, 0, 0);

    let r = h.region();
    assert!(station::set_crafting_input(
        r,
        id,
        1,
        ItemStack::new(items::OAK_LOG, 1)
    ));
    assert!(r.players[&id].inventory.slots[0].is_empty());
    assert_eq!(r.players[&id].inventory.slots[1].item, items::OAK_LOG);
    assert_eq!(
        SEEN.lock().unwrap().pop(),
        Some((types::CRAFTING, 0, items::OAK_PLANKS))
    );
    let map = crate::map::create_map(
        Arc::make_mut(&mut r.global.maps),
        0,
        0,
        0,
        true,
        false,
        "minecraft:overworld",
    );
    for (block, kind, inputs, result, output) in [
        (
            blocks::CARTOGRAPHY_TABLE,
            types::CARTOGRAPHY_TABLE,
            vec![items::FILLED_MAP, items::PAPER],
            2,
            items::FILLED_MAP,
        ),
        (
            blocks::CARTOGRAPHY_TABLE,
            types::CARTOGRAPHY_TABLE,
            vec![items::FILLED_MAP, items::GLASS_PANE],
            2,
            items::FILLED_MAP,
        ),
        (
            blocks::CARTOGRAPHY_TABLE,
            types::CARTOGRAPHY_TABLE,
            vec![items::FILLED_MAP, items::MAP],
            2,
            items::FILLED_MAP,
        ),
        (
            blocks::CRAFTING_TABLE,
            types::CRAFTING,
            vec![items::OAK_LOG],
            0,
            items::OAK_PLANKS,
        ),
        (
            blocks::ANVIL,
            types::ANVIL,
            vec![items::STICK],
            2,
            items::STICK,
        ),
        (
            blocks::GRINDSTONE,
            types::GRINDSTONE,
            vec![items::IRON_SWORD, items::IRON_SWORD],
            2,
            items::IRON_SWORD,
        ),
        (
            blocks::SMITHING_TABLE,
            types::SMITHING,
            vec![
                items::BOLT_ARMOR_TRIM_SMITHING_TEMPLATE,
                items::IRON_CHESTPLATE,
                items::IRON_INGOT,
            ],
            3,
            items::IRON_CHESTPLATE,
        ),
    ] {
        r.chunks.set_block(pos, block);
        assert!(station::try_open(r, id, pos));
        let container_id = r.menus[&id].container_id;
        let start = usize::from(result == 0);
        for (i, &item) in inputs.iter().enumerate() {
            let table = r.menus.get_mut(&id).unwrap().station.as_mut().unwrap();
            table.set_carried(if item == items::FILLED_MAP {
                map.clone()
            } else {
                ItemStack::new(item, 1)
            });
            station::click_menu(
                r,
                id,
                menu::ClickPacket {
                    container_id,
                    state_id: 0,
                    slot: (start + i) as i16,
                    button: 0,
                    input: ContainerInput::Pickup,
                    changed_slots: Default::default(),
                    carried: HashedStack::Empty,
                },
            );
        }
        if kind == types::ANVIL {
            station::on_rename(r, id, "Birch");
        }
        let table = r.menus[&id].station.as_ref().unwrap();
        assert_eq!(
            std::mem::take(&mut *SEEN.lock().unwrap()),
            [(kind, result, output)]
        );
        if inputs.contains(&items::MAP) {
            assert_eq!(table.slot_item(2).count, 2);
        } else {
            assert!(table.slot_item(result as usize).is_empty());
        }
        for (i, &item) in inputs.iter().enumerate() {
            assert_eq!(table.slot_item(start + i).item, item);
        }
        assert!(r.global.maps.get(1).is_none());
        menu::close_menu(r, id);
    }

    for item in [items::BOOK, items::DIAMOND_SWORD] {
        r.players.get_mut(&id).unwrap().enchantment_seed = 42;
        r.chunks.set_block(pos, blocks::ENCHANTING_TABLE);
        assert!(station::try_open(r, id, pos));
        let container_id = r.menus[&id].container_id;
        r.menus
            .get_mut(&id)
            .unwrap()
            .station
            .as_mut()
            .unwrap()
            .set_carried(ItemStack::new(item, 1));
        station::click_menu(
            r,
            id,
            menu::ClickPacket {
                container_id,
                state_id: 0,
                slot: 0,
                button: 0,
                input: ContainerInput::Pickup,
                changed_slots: Default::default(),
                carried: HashedStack::Empty,
            },
        );
        assert_eq!(
            std::mem::take(&mut *SEEN.lock().unwrap()),
            [(types::ENCHANTMENT, 2, item)]
        );
        let table = r.menus[&id].station.as_ref().unwrap();
        let data = table.replay_view().data;
        if item == items::BOOK {
            assert_eq!(data[..4], [2, 5, 3, 42]);
        } else {
            assert_eq!(data, [0, 0, 0, 42, -1, -1, -1, -1, -1, -1]);
            station::on_button(r, id, container_id, 0);
            assert_eq!(r.players[&id].enchantment_seed, 42);
            assert_eq!(
                r.menus[&id].station.as_ref().unwrap().slot_item(0),
                ItemStack::new(item, 1)
            );
        }
        menu::close_menu(r, id);
    }
}
