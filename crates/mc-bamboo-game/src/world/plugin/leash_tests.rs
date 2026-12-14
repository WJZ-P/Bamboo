use super::super::tests::Harness;
use crate::{inbound::PlayerId, plugin::handle};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{
    Entity,
    mob::{
        MobType,
        leash::{self, LeashDelayed},
    },
};
use mc_bamboo_core::{ChunkPos, Vec3};
use std::sync::Mutex;
struct Ties;
static BREAKS: Mutex<Vec<(abi::Handle, abi::Handle, u8)>> = Mutex::new(Vec::new());
impl Plugin for Ties {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::ENTITY_UNLEASH, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::EntityUnleash(e) = event.data {
            assert_eq!(e.subject.entity_type, MobType::Cow.entity_type());
            assert_eq!(event.set_cancelled(true), Status::INVALID);
            BREAKS
                .lock()
                .unwrap()
                .push((e.subject.entity, e.holder, e.reason));
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Ties, static_when = test);
#[test]
fn natural_leash_break_requires_precise_ticks_and_reports_the_old_holder() {
    let mut h = Harness::new(2);
    h.ensure_loaded(&[ChunkPos::new(0, 0)]);
    super::install_fixture(&mut h, bamboo_plugin_v1);
    let r = h.region();
    let mut cow = |x| {
        r.entities
            .spawn(Entity::by_mob_type(MobType::Cow, Vec3::new(x, -60., 2.5)))
    };
    let holder = cow(0.5);
    let far = cow(15.5);
    let near = cow(1.5);
    let missing = cow(2.5);
    for (uid, owner) in [(far, holder), (near, holder), (missing, 99999)] {
        r.entities.with_mut(uid, |e: &mut Entity| {
            leash::set_leashed_to(
                e.kind.mob_mut().unwrap(),
                owner,
                LeashDelayed::Entity([7; 16]),
            )
        });
    }
    r.advance_tick();
    r.block_ticks.set_time(r.tick.game_time());
    assert!(crate::interaction::run_entity_ticks_with_mode(4, r, None).1);
    let id = |uid| handle(PlayerId(uid));
    assert_eq!(
        *BREAKS.lock().unwrap(),
        [
            (id(far), id(holder), abi::UNLEASH_DISTANCE),
            (id(missing), id(99999), abi::UNLEASH_INVALID)
        ]
    );
    for (uid, owner) in [(far, None), (near, Some(holder)), (missing, None)] {
        assert_eq!(
            r.entities
                .get(uid)
                .unwrap()
                .kind
                .mob()
                .and_then(leash::leash_holder),
            owner
        );
    }
}
