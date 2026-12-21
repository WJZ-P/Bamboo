//! Only the observation pass is timed. Entity spawning, AI and physics are outside the sample.
use crate::world::tests::Harness;
use bamboo_plugin::{Event, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::Entity;
use mc_bamboo_core::{ChunkPos, Vec3};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static MODE: AtomicUsize = AtomicUsize::new(0);
static NOTICES: AtomicUsize = AtomicUsize::new(0);
struct Watch;

impl Plugin for Watch {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        match MODE.load(Relaxed) {
            0 => {}
            1 => reg.event(abi::ENTITY_HEALTH_CHANGE, abi::NORMAL, false, 0)?,
            _ => {
                for kind in abi::ENTITY_HEALTH_CHANGE..=abi::ENTITY_ATTRIBUTE_CHANGE {
                    reg.event(kind, abi::NORMAL, false, 0)?;
                }
            }
        }
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, _: &mut Event<'_>, _: u64) -> Result<(), Status> {
        NOTICES.fetch_add(1, Relaxed);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Watch, static_when = test);

#[test]
#[ignore = "manual timing of the end-of-tick subscriber pass"]
fn measure_state_notifications() {
    const COUNT: usize = 5_000;
    for (mode, name) in ["none", "health", "all mob changes"]
        .into_iter()
        .enumerate()
    {
        MODE.store(mode, Relaxed);
        NOTICES.store(0, Relaxed);
        let mut h = Harness::new_with_island_threads(2, false, 0);
        super::install_fixture(&mut h, bamboo_plugin_v1);
        h.ensure_loaded(&[ChunkPos::new(0, 0)]);
        let r = h.region();
        let mut last = 0;
        for i in 0..COUNT {
            last = r
                .entities
                .spawn(Entity::cow(Vec3::new(2. + (i % 10) as f64, -59., 8.)));
        }
        assert_eq!(r.entities.iter_public().count(), COUNT);
        for _ in 0..10 {
            crate::plugin::observe(r);
        }
        let mut ns = Vec::with_capacity(101);
        for _ in 0..101 {
            let start = std::time::Instant::now();
            crate::plugin::observe(std::hint::black_box(&mut *r));
            ns.push(start.elapsed().as_nanos());
        }
        ns.sort_unstable();
        assert_eq!(NOTICES.load(Relaxed), 0);
        r.entities
            .with_mut(last, |e| e.kind.mob_mut().unwrap().health = 7.);
        crate::plugin::observe(r);
        crate::plugin::observe(r);
        assert_eq!(NOTICES.load(Relaxed), usize::from(mode != 0));
        eprintln!(
            "state sample n={COUNT} {name} p50={}ns p95={}ns",
            ns[50], ns[95]
        );
        h.shut_down();
    }
}

mod coverage {
    use super::*;
    use mc_bamboo_data::{items, registries::attribute};
    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};
    use std::sync::Mutex;

    static SEEN: Mutex<Vec<u16>> = Mutex::new(Vec::new());

    struct Record;
    impl Plugin for Record {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            for kind in abi::PLAYER_HEALTH_CHANGE..=abi::ENTITY_ATTRIBUTE_CHANGE {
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
        fn on_event(&self, event: &mut Event<'_>, user: u64) -> Result<(), Status> {
            assert_eq!(event.set_cancelled(true), Status::INVALID);
            SEEN.lock().unwrap().push(user as u16);
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Record, static_when = test);

    #[test]
    fn every_notification_observes_a_committed_change_exactly_once() {
        let mut h = Harness::new(2);
        super::super::install_fixture(&mut h, bamboo_plugin_v1);
        let client = h.join_and_settle("Alex");
        h.ensure_loaded(&[ChunkPos::new(0, 0)]);
        let r = h.region();
        let uid = r.entities.spawn(Entity::cow(Vec3::new(8., -59., 8.)));
        crate::plugin::observe(r);
        SEEN.lock().unwrap().clear();

        let p = r.players.get_mut(&client.id).unwrap();
        p.health.health = 14.;
        p.health.absorption = 2.;
        p.environment.air_supply = 10;
        p.environment.ticks_frozen = 7;
        p.environment.remaining_fire_ticks = 21;
        p.experience.level = 3;
        p.health.food.saturation = 1.25;
        p.health.food.exhaustion = 2.;
        p.on_ground = !p.on_ground;
        *p.inventory.equipment_mut(EquipmentSlot::OffHand).unwrap() =
            ItemStack::new(items::APPLE, 1);
        p.attributes.set_base(attribute::MAX_HEALTH, 30.);
        r.entities
            .with_mut(uid, |e| {
                e.in_water = true;
                e.on_ground = !e.on_ground;
                let m = e.kind.mob_mut().unwrap();
                m.health = 6.;
                m.air_supply = 50;
                m.ticks_frozen = 30;
                m.visible_fire = true;
                m.aggressive = true;
                m.age = -10;
                m.arrows.count = 1;
                m.stingers.count = 2;
                m.silent = true;
                m.equipment
                    .set(EquipmentSlot::Head, ItemStack::new(items::IRON_HELMET, 1));
                m.attributes.set_base(attribute::MAX_HEALTH, 20.);
            })
            .unwrap();
        crate::plugin::observe(r);
        let expected: Vec<_> = (abi::PLAYER_HEALTH_CHANGE..=abi::ENTITY_ATTRIBUTE_CHANGE).collect();
        let actual = std::mem::take(&mut *SEEN.lock().unwrap());
        assert_eq!(actual, expected);
        // Changes reverted before the next observation must not emit notifications.
        let p = r.players.get_mut(&client.id).unwrap();
        p.health.health = 12.;
        p.health.health = 14.;
        r.entities
            .with_mut(uid, |e| e.kind.mob_mut().unwrap().silent = false);
        r.entities
            .with_mut(uid, |e| e.kind.mob_mut().unwrap().silent = true);
        crate::plugin::observe(r);
        crate::plugin::observe(r);
        assert!(SEEN.lock().unwrap().is_empty());
        h.shut_down();
    }
}
