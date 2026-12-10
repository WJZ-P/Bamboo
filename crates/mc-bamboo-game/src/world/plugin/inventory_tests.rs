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
            abi::INVENTORY_CLICK,
            abi::CONTAINER_OPEN,
            abi::CONTAINER_CLOSE,
            abi::ITEM_DROP,
            abi::ITEM_PICKUP,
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
        h.request(&c, click(cid, 54, ContainerInput::Throw));
        h.tick();
        assert_eq!(h.player(&c).inventory.slots[36].count, 3);
        h.request(&c, PlayRequest::ContainerClose { container_id: cid });
        h.tick();
        assert!(!h.player_region(&c).menus.contains_key(&c.id));
        c.take_frames();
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
        h.shut_down();
    }
}
