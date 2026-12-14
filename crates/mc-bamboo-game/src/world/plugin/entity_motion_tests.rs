use super::super::tests::Harness;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{
    World,
    entity::{Entity, mob::MobType},
};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::{items, registries::entity_type};
use mc_bamboo_protocol::item::ItemStack;
use std::sync::Mutex;

struct Motion;
static CALLS: Mutex<Vec<u16>> = Mutex::new(Vec::new());
impl Plugin for Motion {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::ENTITY_KNOCKBACK,
            abi::ENTITY_DROP_ITEM,
            abi::ENTITY_TOGGLE_GLIDE,
            abi::ENTITY_TOGGLE_SWIM,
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
        match event.data {
            EventData::EntityKnockback(e) => {
                assert_eq!(e.subject.entity_type, entity_type::COW);
                assert_eq!((e.strength, e.x, e.y, e.z), (0.6, -0.6, 0., 0.));
            }
            EventData::EntityDropItem(e) => {
                assert_eq!(e.subject.entity_type, entity_type::CHICKEN);
                assert_eq!(e.count, 1);
                assert!([items::EGG, items::BLUE_EGG, items::BROWN_EGG].contains(&e.item_id));
            }
            EventData::EntityToggleGlide(e) => {
                assert_eq!((e.subject.entity_type, e.enabled), (entity_type::PLAYER, 1))
            }
            EventData::EntityToggleSwim(e) => {
                assert_eq!((e.subject.entity_type, e.enabled), (entity_type::PLAYER, 0))
            }
            _ => panic!(),
        }
        CALLS.lock().unwrap().push(kind as u16);
        assert_eq!(event.set_cancelled(true), Status::OK);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Motion, static_when = test);

#[test]
fn motion_veto_preserves_velocity_flags_and_chicken_timer() {
    let mut h = Harness::new(2);
    let id = h.join_and_settle("Ash").id;
    super::install_fixture(&mut h, bamboo_plugin_v1);
    let r = h.region();
    let player = r.players.get_mut(&id).unwrap();
    player.on_ground = false;
    player.inventory.slots[6] = ItemStack::new(items::ELYTRA, 1);
    player.motion.swimming = true;
    crate::player_move::finish_tick(r);
    assert!(r.players[&id].motion.swimming);
    r.players.get_mut(&id).unwrap().motion.swimming = false;
    assert!(!crate::player_glide::try_start(r, id));
    assert!(!r.players[&id].sync.is_fall_flying());
    let cow = r.entities.spawn(Entity::cow(Vec3::new(9.5, -60., 8.5)));
    {
        let (mut level, ticks) = r.block_level();
        let mut world = World::new(&mut level, ticks);
        assert!(world.knockback_mob(cow, 0.6, 1., 0.));
    }
    assert_eq!(r.entities.get(cow).unwrap().delta, Vec3::default());
    let chicken = r.entities.spawn(Entity::by_mob_type(
        MobType::Chicken,
        Vec3::new(10.5, -60., 8.5),
    ));
    let mut row = r.entities.take(chicken).unwrap();
    row.with_mob(|_, mob| mob.egg_time = 1);
    r.entities.put(row);
    r.advance_tick();
    r.block_ticks.set_time(r.tick.game_time());
    assert!(!crate::interaction::run_entity_ticks_with_mode(4, r, None).1);
    assert!(
        (6000..12000).contains(
            &r.entities
                .get(chicken)
                .unwrap()
                .kind
                .mob()
                .unwrap()
                .egg_time
        )
    );
    assert_eq!(r.entities.iter().count(), 2);
    assert_eq!(
        *CALLS.lock().unwrap(),
        [
            abi::ENTITY_TOGGLE_SWIM,
            abi::ENTITY_TOGGLE_GLIDE,
            abi::ENTITY_KNOCKBACK,
            abi::ENTITY_DROP_ITEM
        ]
    );
}
