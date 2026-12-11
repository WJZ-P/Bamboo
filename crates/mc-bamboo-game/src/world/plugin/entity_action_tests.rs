use super::super::tests::Harness;
use super::*;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{Entity, JavaRandom, mob::MobType};
use mc_bamboo_core::{BlockPos, Hand, Vec3};
use mc_bamboo_data::items;
use mc_bamboo_protocol::item::ItemStack;
use std::sync::Mutex;

static EVENTS: Mutex<Vec<(u16, u64, u64)>> = Mutex::new(Vec::new());

#[derive(Debug, PartialEq, Eq)]
struct RideDecision {
    rider: u64,
    vehicle: u64,
    mounting: bool,
    reason: u8,
    can_cancel: u8,
    status: Status,
}
static RIDES: Mutex<Vec<RideDecision>> = Mutex::new(Vec::new());

struct Listener;
impl Plugin for Listener {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::ENTITY_TAME,
            abi::ENTITY_BREED,
            abi::PROJECTILE_HIT,
            abi::TARGET_CHANGE,
            abi::ENTITY_RIDE,
        ] {
            reg.event(kind, abi::NORMAL, false, u64::from(kind))?;
        }
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, e: &mut Event<'_>, kind: u64) -> Result<(), Status> {
        let (a, b) = match e.data {
            EventData::EntityRide(v) => {
                EVENTS
                    .lock()
                    .unwrap()
                    .push((abi::ENTITY_RIDE, v.rider, v.vehicle));
                RIDES.lock().unwrap().push(RideDecision {
                    rider: v.rider,
                    vehicle: v.vehicle,
                    mounting: v.mounting != 0,
                    reason: v.reason,
                    can_cancel: v.can_cancel,
                    status: e.set_cancelled(true),
                });
                return Ok(());
            }
            EventData::EntityTame(v) => (v.subject.entity, v.player),
            EventData::TargetChange(v) => (v.subject.entity, v.proposed),
            EventData::ProjectileHit(v) => (v.subject.entity, v.target),
            EventData::EntityBreed(v) => (v.parent, v.partner),
            _ => return Err(Status::INVALID),
        };
        EVENTS.lock().unwrap().push((kind as u16, a, b));
        e.set_cancelled(true);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Listener, static_when = test);

fn scene(islands: usize, entity_threads: usize) -> Vec<(u16, u64, u64)> {
    let mut h = Harness::new_islands(2, islands);
    if let Some(s) = h.world.plugins.take() {
        s.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("actions", std::path::Path::new("."), bamboo_plugin_v1())
            .unwrap();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
    h.set_entity_threads(entity_threads);
    let c = h.join_and_settle("Guest");
    let remote = h.join_and_settle("Remote");
    h.move_to(&remote, 408.5, 8.5);
    h.receive_all_chunks(&remote);
    assert_ne!(
        h.world.islands.island_of_player(c.id),
        h.world.islands.island_of_player(remote.id)
    );
    let pos = h.player(&c).position();
    let p = h.player_region(&c).players.get_mut(&c.id).unwrap();
    p.inventory.slots[36] = ItemStack::new(items::BONE, 16);
    h.region().entities.set_entity_seeds(9);
    h.region().random.source().set_seed(12);
    let mut wolf = Entity::by_mob_type(MobType::Wolf, pos.add(Vec3::new(1.0, 0.0, 0.0)));
    wolf.with_mob(|_, m| m.no_ai = true);
    let wolf = h.spawn_entity(wolf);
    h.region()
        .entities
        .with_mut(wolf, |e| e.random = JavaRandom::new(0));
    EVENTS.lock().unwrap().clear();
    RIDES.lock().unwrap().clear();
    h.request(
        &c,
        PlayRequest::Interact {
            entity_id: wolf,
            hand: Hand::Main,
            location: Vec3::default(),
            using_secondary_action: false,
        },
    );
    h.tick();
    assert!(
        !h.region()
            .entities
            .get(wolf)
            .unwrap()
            .kind
            .mob()
            .unwrap()
            .tame
            .is_tame()
    );
    let mut parents = Vec::new();
    for x in [1.0, 1.5] {
        let mut cow = Entity::cow(pos.add(Vec3::new(x, 0.0, 2.0)));
        cow.with_mob(|_, m| m.in_love = 600);
        parents.push(h.spawn_entity(cow));
    }
    for _ in 0..100 {
        h.tick();
    }
    use mc_bamboo_blocks::entity::thrown_egg::{EggShot, ThrowableKind};
    let wall = BlockPos::containing(pos).offset(4, 2, 0);
    h.player_region(&c)
        .chunks
        .set_block(wall, mc_bamboo_data::blocks::STONE);
    let start = Vec3::new(
        f64::from(wall.x) - 0.5,
        f64::from(wall.y) + 0.5,
        f64::from(wall.z) + 0.5,
    );
    let shot = EggShot {
        position: start,
        direction: Vec3::new(1.0, 0.0, 0.0),
        power: 2.0,
        uncertainty: 0.0,
        projectile: ThrowableKind::Egg,
        source_movement: None,
        owner: None,
        owner_uuid: None,
        item: ItemStack::new(items::EGG, 1),
    };
    let mut egg = Entity::thrown_egg(&shot);
    egg.delta = Vec3::new(2.0, 0.0, 0.0);
    let egg = h.spawn_entity(egg);
    h.tick();
    assert!(h.region().entities.public_at(egg).unwrap().position.x > f64::from(wall.x + 1));
    let golem = h.spawn_entity(Entity::by_mob_type(
        MobType::IronGolem,
        pos.add(Vec3::new(2.0, 0.0, 0.0)),
    ));
    let mut hostile = Entity::by_mob_type(MobType::Zombie, pos.add(Vec3::new(3.0, 0.0, 0.0)));
    hostile.with_mob(|_, m| m.no_ai = true);
    let hostile = h.spawn_entity(hostile);
    for _ in 0..40 {
        h.tick();
    }
    assert_eq!(
        h.region()
            .entities
            .get(golem)
            .unwrap()
            .kind
            .mob()
            .unwrap()
            .target,
        None
    );
    use crate::command::{ride, select::Target};
    let vehicle = h.spawn_entity(Entity::by_mob_type(MobType::Horse, pos));
    let region = h.player_region(&c);
    assert!(!ride::force_mount(region, Target::Player(c.id), vehicle));
    assert_eq!(region.players[&c.id].riding.vehicle, None);
    assert!(!ride::force_mount(region, Target::World(wolf), vehicle));
    assert_eq!(region.entities.public_at(wolf).unwrap().vehicle, None);
    assert!(crate::riding::reattach_passenger(region, c.id, vehicle));
    assert!(!ride::force_dismount(region, Target::Player(c.id), vehicle));
    assert_eq!(region.players[&c.id].riding.vehicle, Some(vehicle));
    region.entities.remove(vehicle);
    crate::riding::tick(region);
    h.tick();
    assert_eq!(h.player(&c).riding.vehicle, None);
    h.region().entities.remove(golem);
    let other = h.join_and_settle("Passenger");
    let boat = h.spawn_entity(Entity::boat(
        mc_bamboo_data::registries::entity_type::OAK_BOAT,
        pos,
    ));
    let region = h.player_region(&c);
    assert!(crate::riding::reattach_after_transit(
        region,
        c.id,
        boat,
        Some(mc_bamboo_blocks::entity::hooks::RideReason::Dimension)
    ));
    assert!(crate::riding::reattach_passenger(region, other.id, boat));
    h.leave(&other);
    h.tick();
    assert_eq!(h.player(&c).riding.vehicle, Some(boat));
    assert_eq!(
        crate::riding::passengers(h.player_region(&c), boat),
        [c.id.0]
    );
    let events = std::mem::take(&mut *EVENTS.lock().unwrap());
    let id = |uid| crate::plugin::handle(PlayerId(uid));
    assert!(
        events.contains(&(abi::ENTITY_TAME, id(wolf), id(c.id.0))),
        "{events:?}"
    );
    assert!(
        events.iter().any(|&(k, a, b)| k == abi::ENTITY_BREED
            && [a, b].contains(&id(parents[0]))
            && [a, b].contains(&id(parents[1]))),
        "{events:?}"
    );
    assert!(
        events.contains(&(abi::PROJECTILE_HIT, id(egg), 0)),
        "{events:?}"
    );
    assert!(
        events.contains(&(abi::TARGET_CHANGE, id(golem), id(hostile))),
        "{events:?}"
    );
    assert_eq!(
        events
            .iter()
            .filter(|&&(k, a, b)| (k, a, b) == (abi::ENTITY_RIDE, id(c.id.0), id(vehicle)))
            .count(),
        3
    );
    assert!(events.contains(&(abi::ENTITY_RIDE, id(wolf), id(vehicle))));
    let expected = [
        (c.id.0, vehicle, true, abi::RIDE_VOLUNTARY),
        (wolf, vehicle, true, abi::RIDE_VOLUNTARY),
        (c.id.0, vehicle, false, abi::RIDE_VOLUNTARY),
        (c.id.0, vehicle, false, abi::RIDE_VEHICLE_REMOVED),
        (c.id.0, boat, true, abi::RIDE_DIMENSION),
        (other.id.0, boat, false, abi::RIDE_PASSENGER_REMOVED),
    ]
    .map(|(r, v, mounting, reason)| RideDecision {
        rider: id(r),
        vehicle: id(v),
        mounting,
        reason,
        can_cancel: u8::from(reason == abi::RIDE_VOLUNTARY),
        status: if reason == abi::RIDE_VOLUNTARY {
            Status::OK
        } else {
            Status::INVALID
        },
    });
    assert_eq!(*RIDES.lock().unwrap(), expected);
    h.shut_down();
    events
}

#[test]
fn refused_entity_actions_follow_precise_order() {
    let expected = scene(0, 0);
    assert_eq!(scene(0, 4), expected);
    assert_eq!(scene(2, 4), expected);
}
