use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_core::Vec3;
use std::{
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

use super::super::tests::Harness;

/// `REFUSE` 为真时挡住所有非玩家实体穿门；记下每次的 (实体类型, 目标维度, 门的种类)。
/// Refuses every portal trip while `REFUSE` is set; records (type, target, portal kind).
struct Warden;
static REFUSE: AtomicBool = AtomicBool::new(true);
static SEEN: Mutex<Vec<(i32, u64, u8)>> = Mutex::new(Vec::new());

impl Plugin for Warden {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::ENTITY_PORTAL, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::EntityPortal(portal) = event.data {
            SEEN.lock()
                .unwrap()
                .push((portal.entity_type, portal.to, portal.portal));
            if REFUSE.load(Ordering::Relaxed) {
                assert_eq!(event.set_cancelled(true), Status::OK);
            }
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Warden, static_when = test);

/// 真插件挡住牛走末地传送门：牛留在原岛、没有离开记录；放行后牛离开。
///
/// A real plugin stops a cow at an end portal: it stays on its island with no departure;
/// allowed, it leaves.
#[test]
fn a_real_plugin_keeps_entities_out_of_portals() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let _client = h.join_and_settle("Keeper");
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("warden", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let region = h.region();
    let uid = region.entities.spawn(Entity::by_mob_type(
        MobType::Cow,
        Vec3::new(8.5, -60.0, 8.5),
    ));

    REFUSE.store(true, Ordering::Relaxed);
    crate::end_portal::send_entity_through(region, uid);
    assert!(region.dimension_departures.is_empty());
    assert!(region.entities.public_at(uid).is_some());

    REFUSE.store(false, Ordering::Relaxed);
    crate::end_portal::send_entity_through(region, uid);
    assert_eq!(region.dimension_departures.len(), 1);
    assert!(region.entities.public_at(uid).is_none());

    let cow = mc_bamboo_data::registries::entity_type::COW;
    let end = mc_bamboo_core::dimension::DimId::End.index() as u64;
    let seen = std::mem::take(&mut *SEEN.lock().unwrap());
    assert_eq!(seen, vec![(cow, end, abi::PORTAL_END); 2]);
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
