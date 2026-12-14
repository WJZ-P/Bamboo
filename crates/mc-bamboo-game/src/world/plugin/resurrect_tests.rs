use super::super::tests::Harness;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{
    World,
    entity::{
        Entity,
        mob::{DamageKind, DamageSource},
    },
};
use mc_bamboo_core::Hand;
use mc_bamboo_data::{items, registries::entity_type};
use mc_bamboo_protocol::item::ItemStack;
use std::{path::Path, sync::Mutex};

struct Rescue;
static SEEN: Mutex<Vec<(i32, u8, i32, bool)>> = Mutex::new(Vec::new());

impl Plugin for Rescue {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::ENTITY_RESURRECT, abi::NORMAL, false, 0)?;
        Ok(Self)
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::EntityResurrect(e) = event.data else {
            unreachable!()
        };
        assert_eq!(
            e.player,
            if e.subject.entity_type == entity_type::PLAYER {
                e.subject.entity
            } else {
                0
            }
        );
        SEEN.lock()
            .unwrap()
            .push((e.subject.entity_type, e.hand, e.item_id, event.cancelled()));
        assert_eq!(event.set_cancelled(e.hand == 0), Status::OK);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Rescue, static_when = test);

#[test]
fn resurrection_visits_main_then_off_and_can_save_an_unprotected_victim() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let id = h.join_and_settle("Ash").id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("rescue", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let region = h.region();
    let held = items::TOTEM_OF_UNDYING;
    let player = region.players.get_mut(&id).unwrap();
    let main = player.inventory.hand_slot(Hand::Main);
    let off = player.inventory.hand_slot(Hand::Off);
    player.health.health = 0.0;
    player.inventory.slots[main] = ItemStack::new(held, 1);
    player.inventory.slots[off] = ItemStack::new(held, 1);
    let mut try_save = |kind| {
        crate::player_totem::check(
            &mut region.hurt_parts(),
            id,
            &DamageSource::environment(kind),
            &mut None,
        )
    };
    assert!(!try_save(DamageKind::OutOfWorld));
    assert!(!try_save(DamageKind::Generic));
    let player = region.players.get_mut(&id).unwrap();
    assert_eq!(player.inventory.slots[main].count, 1);
    assert_eq!(player.inventory.slots[off].count, 1);
    assert_eq!(player.health.health, 0.0);
    assert_eq!(player.item_use_stats.item_used(held), 0);
    player.inventory.slots[main] = ItemStack::empty();
    let source = DamageSource::environment(DamageKind::Generic);
    for _ in 0..2 {
        let player = region.players.get_mut(&id).unwrap();
        player.health.health = 0.0;
        player.health.absorption = 0.0;
        assert!(crate::player_totem::check(
            &mut region.hurt_parts(),
            id,
            &source,
            &mut None
        ));
        let player = &region.players[&id];
        assert!(player.inventory.slots[off].is_empty());
        assert_eq!(player.health.health, 1.0);
        assert_eq!(player.health.absorption, 8.0);
        assert_eq!(player.item_use_stats.item_used(held), 1);
    }
    let uid = region
        .entities
        .spawn(Entity::cow(region.players[&id].position()));
    {
        let (mut level, ticks) = region.entity_level();
        assert!(World::new(&mut level, ticks).hurt_mob(uid, source, 100.0));
    }
    let cow = region.entities.get(uid).unwrap();
    assert_eq!(cow.kind.mob().unwrap().health, 1.0);
    assert_eq!(
        *SEEN.lock().unwrap(),
        [
            (entity_type::PLAYER, 0, held, false),
            (entity_type::PLAYER, 1, held, false),
            (entity_type::PLAYER, abi::RESURRECT_NO_HAND, 0, true),
            (entity_type::COW, abi::RESURRECT_NO_HAND, 0, true),
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
