use super::super::tests::Harness;
use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{BlockPos, Direction, Hand};
use mc_bamboo_data::{blocks, items, packets::play::clientbound, registries::menu};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{ContainerInput, HashedStack, PlayerActionKind},
};
use std::sync::Mutex;

static EVENTS: Mutex<Vec<(u16, i32, i32)>> = Mutex::new(Vec::new());
struct Listener(Api);
impl Plugin for Listener {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::ENCHANT_ITEM,
            abi::INVENTORY_DRAG,
            abi::CRAFT_RESULT,
            abi::HELD_SLOT_CHANGE,
            abi::ITEM_CONSUME,
            abi::INVENTORY_CLICK,
            abi::CONTAINER_OPEN,
            abi::CONTAINER_CLOSE,
            abi::ITEM_DROP,
            abi::ITEM_PICKUP,
            abi::EXPERIENCE_CHANGE,
        ] {
            reg.event(kind, abi::NORMAL, false, u64::from(kind))?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, e: &mut Event<'_>, kind: u64) -> Result<(), Status> {
        let (a, b, deny) = match e.data {
            EventData::InventoryDrag(v, slots) => {
                assert_eq!(slots, [1, 0, 2, 0]);
                (v.mode, v.count, true)
            }
            EventData::CraftResult(v) => (v.item, v.count, v.item == items::OAK_PLANKS),
            EventData::HeldSlotChange(v) => (i32::from(v.previous), i32::from(v.proposed), true),
            EventData::ItemConsume(v) => (v.item, v.count, true),
            EventData::ContainerOpen(v) => (v.menu_type, 0, v.menu_type == menu::CRAFTING),
            EventData::ContainerClose(v) => {
                e.set_cancelled(true);
                assert!(!e.cancelled());
                (v.container, 0, false)
            }
            EventData::InventoryClick(v) => (
                v.container,
                v.slot,
                v.slot == 36 && v.input == ContainerInput::Pickup as i32,
            ),
            EventData::EnchantItem(v) => {
                assert!(v.required_level > 0 && v.required_level <= 20);
                assert!(v.enchantments > 0);
                (v.item, v.button, v.button == 1)
            }
            EventData::ExperienceChange(v) => (v.old_level, v.level, true),
            EventData::ItemDrop(v) => {
                assert_eq!(
                    self.0.inventory_slot(e.player, 0).err(),
                    Some(Status::UNAVAILABLE)
                );
                (v.item, v.count, true)
            }
            EventData::ItemPickup(v) => (v.item, v.count, true),
            _ => return Ok(()),
        };
        EVENTS.lock().unwrap().push((kind as u16, a, b));
        e.set_cancelled(deny);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Listener, static_when = test);

#[test]
fn inventory_events_preserve_the_cursor_slots_and_ground_stack_on_refusal() {
    for threads in [0, 2] {
        let mut h = Harness::new_islands(2, threads);
        if let Some(s) = h.world.plugins.take() {
            s.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register("inventory", std::path::Path::new("."), bamboo_plugin_v1())
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let c = h.join_and_settle("Guest");
        let remote = h.join_and_settle("Remote");
        h.move_to(&remote, 408.5, 8.5);
        h.receive_all_chunks(&remote);
        assert_ne!(
            h.world.islands.island_of_player(c.id),
            h.world.islands.island_of_player(remote.id)
        );
        h.request(&c, PlayRequest::SetCarriedItem { slot: 1 });
        h.tick();
        assert_eq!(h.player(&c).inventory.selected, 0);
        assert!(
            c.take_frames()
                .iter()
                .any(|f| f.id == clientbound::SET_HELD_SLOT)
        );
        {
            let p = h.player_region(&c).players.get_mut(&c.id).unwrap();
            p.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
            p.inventory.slots[36] = ItemStack::new(items::MILK_BUCKET, 1);
        }
        h.request(
            &c,
            PlayRequest::UseItem {
                hand: Hand::Main,
                sequence: 1,
                yaw: 0.0,
                pitch: 0.0,
            },
        );
        for _ in 0..35 {
            h.tick();
        }
        assert!(h.player(&c).use_item.is_none());
        assert_eq!(h.player(&c).inventory.slots[36].item, items::MILK_BUCKET);
        let feet = BlockPos::containing(h.player(&c).position());
        h.player_region(&c)
            .players
            .get_mut(&c.id)
            .unwrap()
            .inventory
            .slots[36] = ItemStack::new(items::STICK, 3);
        let pos = feet.offset(1, 0, 0);
        let open = |sequence| PlayRequest::UseItemOn {
            hand: Hand::Main,
            pos,
            face: Direction::Up,
            cursor: (0.5, 1.0, 0.5),
            inside: false,
            world_border_hit: false,
            sequence,
        };
        h.player_region(&c)
            .chunks
            .set_block(pos, blocks::CRAFTING_TABLE);
        h.request(&c, open(1));
        h.tick();
        assert!(!h.player_region(&c).menus.contains_key(&c.id));
        h.player_region(&c).chunks.set_block(pos, blocks::BARREL);
        h.request(&c, open(2));
        h.tick();
        let cid = h.player_region(&c).menus[&c.id].container_id;
        let click = |container_id, slot, input| PlayRequest::ContainerClick {
            container_id,
            state_id: 0,
            slot,
            button: 0,
            input,
            changed_slots: Default::default(),
            carried: HashedStack::Empty,
        };
        h.player_region(&c)
            .menus
            .get_mut(&c.id)
            .unwrap()
            .set_carried(ItemStack::new(items::STICK, 4));
        for (slot, button) in [(-999, 0), (1, 1), (2, 1), (-999, 2)] {
            h.request(
                &c,
                PlayRequest::ContainerClick {
                    container_id: cid,
                    state_id: 0,
                    slot,
                    button,
                    input: ContainerInput::QuickCraft,
                    changed_slots: Default::default(),
                    carried: HashedStack::Empty,
                },
            );
        }
        h.tick();
        assert_eq!(h.player_region(&c).menus[&c.id].carried().count, 4);
        h.player_region(&c)
            .menus
            .get_mut(&c.id)
            .unwrap()
            .set_carried(ItemStack::empty());
        h.request(&c, click(cid, 54, ContainerInput::Throw));
        h.tick();
        assert_eq!(h.player(&c).inventory.slots[36].count, 3);
        h.request(&c, PlayRequest::ContainerClose { container_id: cid });
        h.tick();
        assert!(!h.player_region(&c).menus.contains_key(&c.id));
        crate::menu::station::set_crafting_input(
            h.player_region(&c),
            c.id,
            1,
            ItemStack::new(items::OAK_LOG, 3),
        );
        c.take_frames();
        h.request(&c, click(0, 0, ContainerInput::QuickMove));
        h.tick();
        assert_eq!(h.player(&c).inventory.slots[1].count, 3);
        assert_eq!(h.player(&c).inventory.slots[0].item, items::OAK_PLANKS);
        assert!(
            c.take_frames()
                .iter()
                .any(|f| f.id == clientbound::CONTAINER_SET_CONTENT)
        );
        h.request(&c, click(0, 36, ContainerInput::Pickup));
        h.tick();
        assert!(
            c.take_frames()
                .iter()
                .any(|f| f.id == clientbound::CONTAINER_SET_CONTENT)
        );
        h.request(&c, click(0, 36, ContainerInput::Throw));
        h.tick();
        h.request(
            &c,
            PlayRequest::PlayerAction {
                action: PlayerActionKind::DropAllItems,
                pos: feet,
                face: Direction::Down,
                sequence: 3,
            },
        );
        h.tick();
        assert_eq!(h.player(&c).inventory.slots[36].count, 3);
        let at = h.player(&c).position();
        let mut ground = Entity::ground_item(at, ItemStack::new(items::APPLE, 2));
        ground.ground_mut().unwrap().pickup_delay = 0;
        let uid = h.spawn_entity(ground);
        h.tick();
        assert_eq!(
            h.player_region(&c)
                .entities
                .get(uid)
                .unwrap()
                .ground()
                .unwrap()
                .stack
                .count,
            2
        );
        let log = std::mem::take(&mut *EVENTS.lock().unwrap());
        for e in [
            (abi::INVENTORY_DRAG, 0, 4),
            (abi::CRAFT_RESULT, items::OAK_PLANKS, 4),
            (abi::HELD_SLOT_CHANGE, 0, 1),
            (abi::ITEM_CONSUME, items::MILK_BUCKET, 1),
            (abi::CONTAINER_OPEN, menu::CRAFTING, 0),
            (abi::CONTAINER_OPEN, menu::GENERIC_9X3, 0),
            (abi::CONTAINER_CLOSE, cid, 0),
            (abi::INVENTORY_CLICK, cid, 54),
            (abi::INVENTORY_CLICK, 0, 36),
            (abi::ITEM_DROP, items::STICK, 3),
            (abi::ITEM_PICKUP, items::APPLE, 2),
        ] {
            assert!(log.contains(&e), "{e:?} {log:?}");
        }
        assert_eq!(
            log.iter()
                .filter(|e| **e == (abi::ITEM_DROP, items::STICK, 1))
                .count(),
            2,
            "{log:?}"
        );
        {
            let p = h.player_region(&c).players.get_mut(&c.id).unwrap();
            p.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
            p.experience.level = 20;
            p.enchantment_seed = 42;
        }
        h.player_region(&c).chunks.set_block(pos, blocks::ANVIL);
        h.request(&c, open(4));
        h.tick();
        let mid = h.player_region(&c).menus[&c.id].container_id;
        h.player_region(&c)
            .menus
            .get_mut(&c.id)
            .unwrap()
            .station
            .as_mut()
            .unwrap()
            .set_slot(0, ItemStack::new(items::DIAMOND_SWORD, 1));
        h.request(
            &c,
            PlayRequest::RenameItem {
                name: "Home".to_owned(),
            },
        );
        h.tick();
        h.request(&c, click(mid, 2, ContainerInput::Pickup));
        h.tick();
        assert!(h.player_region(&c).menus[&c.id].carried().is_empty());
        assert_eq!(h.player(&c).experience.level, 20);
        assert!(
            EVENTS
                .lock()
                .unwrap()
                .contains(&(abi::EXPERIENCE_CHANGE, 20, 19))
        );
        h.request(&c, PlayRequest::ContainerClose { container_id: mid });
        h.tick();
        assert!(
            h.player(&c)
                .inventory
                .slots
                .iter()
                .any(|s| s.item == items::DIAMOND_SWORD)
        );
        let sword_slot = h
            .player(&c)
            .inventory
            .slots
            .iter()
            .position(|s| s.item == items::DIAMOND_SWORD)
            .unwrap();
        h.player_region(&c)
            .players
            .get_mut(&c.id)
            .unwrap()
            .inventory
            .slots[44] = ItemStack::new(items::LAPIS_LAZULI, 3);
        h.player_region(&c)
            .chunks
            .set_block(pos, blocks::ENCHANTING_TABLE);
        h.request(&c, open(5));
        h.tick();
        let mid = h.player_region(&c).menus[&c.id].container_id;
        h.request(
            &c,
            click(mid, (sword_slot - 9 + 2) as i16, ContainerInput::QuickMove),
        );
        h.tick();
        h.request(&c, click(mid, 37, ContainerInput::QuickMove));
        h.tick();
        EVENTS.lock().unwrap().clear();
        for button_id in [3, 1] {
            h.request(
                &c,
                PlayRequest::ContainerButtonClick {
                    container_id: mid,
                    button_id,
                },
            );
            h.tick();
        }
        let decisions = || {
            EVENTS
                .lock()
                .unwrap()
                .iter()
                .copied()
                .filter(|(event, _, _)| {
                    matches!(*event, abi::ENCHANT_ITEM | abi::EXPERIENCE_CHANGE)
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(decisions(), [(abi::ENCHANT_ITEM, items::DIAMOND_SWORD, 1)]);
        let station = h.player_region(&c).menus[&c.id].station.as_ref().unwrap();
        assert_eq!(
            station.slot_item(0),
            ItemStack::new(items::DIAMOND_SWORD, 1)
        );
        assert_eq!(station.slot_item(1), ItemStack::new(items::LAPIS_LAZULI, 3));
        assert_eq!(h.player(&c).enchantment_seed, 42);
        assert_eq!(h.player(&c).experience.level, 20);
        let button = 0;
        EVENTS.lock().unwrap().clear();
        h.request(
            &c,
            PlayRequest::ContainerButtonClick {
                container_id: mid,
                button_id: button,
            },
        );
        h.tick();
        assert!(
            EVENTS
                .lock()
                .unwrap()
                .contains(&(abi::EXPERIENCE_CHANGE, 20, 19 - button))
        );
        assert_eq!(
            decisions(),
            [
                (abi::ENCHANT_ITEM, items::DIAMOND_SWORD, 0),
                (abi::EXPERIENCE_CHANGE, 20, 19),
            ]
        );
        assert_eq!(h.player(&c).enchantment_seed, 42);
        assert_eq!(h.player(&c).experience.level, 20);
        h.request(&c, PlayRequest::ContainerClose { container_id: mid });
        h.tick();
        assert!(
            h.player(&c)
                .inventory
                .slots
                .iter()
                .any(|s| s.item == items::LAPIS_LAZULI && s.count == 3)
        );
        EVENTS.lock().unwrap().clear();
        h.shut_down();
    }
}
