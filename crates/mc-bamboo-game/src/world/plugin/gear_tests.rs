use super::super::tests::Harness;
use crate::{entity_sync, interaction, player_weapon, sleep};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_core::{BlockPos, Hand};
use mc_bamboo_data::{blocks, items};
use mc_bamboo_protocol::{item::ItemStack, packet::play::GameMode};
use std::sync::Mutex;
struct Gear;
static CALLS: Mutex<Vec<u16>> = Mutex::new(Vec::new());
impl Plugin for Gear {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::PLAYER_RIPTIDE,
            abi::PLAYER_ELYTRA_BOOST,
            abi::PLAYER_ARMOR_CHANGE,
            abi::PLAYER_SET_SPAWN,
            abi::PLAYER_STOP_USING_ITEM,
        ] {
            reg.event(kind, abi::NORMAL, false, kind.into())?;
        }
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, kind: u64) -> Result<(), Status> {
        let expected = match event.data {
            EventData::PlayerRiptide(e) => {
                assert_eq!((e.hand, e.strength), (0, 1.5));
                Status::OK
            }
            EventData::PlayerElytraBoost(e) => {
                assert_eq!((e.hand, e.count), (0, 3));
                Status::OK
            }
            EventData::PlayerArmorChange(e) => {
                assert_eq!((e.slot, e.previous, e.current), (4, -1, items::ELYTRA));
                Status::INVALID
            }
            EventData::PlayerSetSpawn(e) => {
                assert_eq!((e.cause, e.forced, e.pos.x), (abi::SET_SPAWN_ANCHOR, 0, 11));
                Status::OK
            }
            EventData::PlayerStopUsingItem(e) => {
                assert_eq!((e.item_id, e.hand, e.ticks), (items::TRIDENT, 0, 10));
                Status::INVALID
            }
            _ => panic!(),
        };
        assert_eq!(event.set_cancelled(true), expected);
        CALLS.lock().unwrap().push(kind as u16);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Gear, static_when = test);
#[test]
fn gear_events_preserve_armor_deny_launches_and_count_stop_once() {
    let mut h = Harness::new(2);
    let id = h.join_and_settle("Leaf").id;
    let feet = BlockPos::containing(h.region().players[&id].position());
    h.set_block(feet, blocks::WATER);
    super::install_fixture(&mut h, bamboo_plugin_v1);
    let r = h.region();
    let p = r.players.get_mut(&id).unwrap();
    p.game_mode = GameMode::Survival;
    let trident = player_weapon::tests::enchanted("minecraft:riptide", 1);
    p.inventory.slots[36] = trident.clone();
    assert!(player_weapon::start(r, id, Hand::Main));
    for _ in 0..10 {
        player_weapon::tick(r);
    }
    player_weapon::release(r, id);
    player_weapon::release(r, id);
    let p = r.players.get_mut(&id).unwrap();
    assert!(!p.auto_spin_attack.is_active());
    assert_eq!(p.inventory.slots[36], trident);
    p.inventory.slots[36] = ItemStack::new(items::FIREWORK_ROCKET, 3);
    p.inventory.slots[6] = ItemStack::new(items::ELYTRA, 1);
    p.sync.set_fall_flying(true);
    entity_sync::send_equipment_changes(r);
    entity_sync::send_equipment_changes(r);
    interaction::on_use_item(r, id, Hand::Main, 1, (0., 0.));
    assert_eq!(r.players[&id].inventory.slots[36].count, 3);
    assert_eq!(r.entities.iter().count(), 0);
    sleep::on_respawn_anchor_set_spawn(r, id, BlockPos::new(11, -60, 8));
    assert!(r.players[&id].respawn.is_none());
    assert_eq!(
        *CALLS.lock().unwrap(),
        [
            abi::PLAYER_STOP_USING_ITEM,
            abi::PLAYER_RIPTIDE,
            abi::PLAYER_ARMOR_CHANGE,
            abi::PLAYER_ELYTRA_BOOST,
            abi::PLAYER_SET_SPAWN
        ]
    );
}
