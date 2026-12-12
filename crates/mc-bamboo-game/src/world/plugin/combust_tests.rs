use super::super::tests::Harness;
use crate::player_environment::{
    BlockEffectsStart, InsideCollector, finish_block_effects, fire_inside, lava_inside,
};
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{
    BlockState, World,
    entity::mob::{DamageKind, DamageSource},
};
use mc_bamboo_data::{blocks, registries::entity_type};
use mc_bamboo_protocol::packet::play::GameMode;
use std::{path::Path, sync::Mutex};

struct Fireproof;
static SEEN: Mutex<Vec<(u8, i32, abi::Handle)>> = Mutex::new(Vec::new());

impl Plugin for Fireproof {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::ENTITY_COMBUST, abi::NORMAL, false, 0)?;
        Ok(Self)
    }

    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }

    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let EventData::EntityCombust(fire) = event.data else {
            unreachable!()
        };
        assert_eq!(fire.subject.entity_type, entity_type::PLAYER);
        SEEN.lock()
            .unwrap()
            .push((fire.cause, fire.ticks, fire.combuster));
        assert_eq!(event.set_cancelled(true), Status::OK);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Fireproof, static_when = test);

#[test]
fn refused_player_combust_preserves_the_hit_and_skips_ignition() {
    let mut h = Harness::new(8);
    if let Some(session) = h.world.plugins.take() {
        session.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let id = h.join_and_settle("Ash").id;
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("fireproof", Path::new("."), bamboo_plugin_v1())
            .unwrap()
    }
    h.world.install_plugins(loader.freeze().unwrap(), false);
    let region = h.region();
    let player = region.players.get_mut(&id).unwrap();
    player.game_mode = GameMode::Survival;
    player.environment.ticks_frozen = 12;
    let mut arrow = DamageSource::environment(DamageKind::Arrow);
    arrow.arrow_ignite_ticks = 100;
    let uid = mc_bamboo_blocks::entity::FIRST_ENTITY_ID;
    arrow.direct = Some(uid);
    {
        let (mut level, ticks) = region.entity_level();
        let mut world = World::new(&mut level, ticks);
        assert!(world.hurt_player_from_mob(id.0, arrow, 3.0, None));
    }
    let player = &region.players[&id];
    assert_eq!(player.health.health, 17.0);
    assert_eq!(player.environment.ticks_frozen, 12);
    assert!(player.environment.remaining_fire_ticks <= 0);
    let mut small = DamageSource::environment(DamageKind::UnattributedFireball);
    small.direct = Some(uid);
    small.direct_type = Some(entity_type::SMALL_FIREBALL);
    small.arrow_ignite_ticks = 100;
    {
        let (mut level, ticks) = region.entity_level();
        let mut world = World::new(&mut level, ticks);
        assert!(!world.hurt_player_from_mob(id.0, small, 1.0, None));
    }
    assert_eq!(region.players[&id].environment.ticks_frozen, 12);
    for lava in [false, true] {
        let player = region.players.get_mut(&id).unwrap();
        player.environment.remaining_fire_ticks = 0;
        let mut collector = InsideCollector::new();
        if lava {
            lava_inside(&mut collector);
        } else {
            fire_inside(&mut collector, BlockState(blocks::FIRE));
        }
        let start = BlockEffectsStart::of(player);
        finish_block_effects(region, id, start, collector);
        assert!(region.players[&id].environment.remaining_fire_ticks <= 0);
    }
    let bolt = uid + 1;
    for before in [-1, 0] {
        let player = region.players.get_mut(&id).unwrap();
        player.environment.remaining_fire_ticks = before;
        player.environment.ticks_frozen = 5;
        let (mut level, _) = region.entity_level();
        assert!(mc_bamboo_blocks::Level::lightning_fire_player_now(
            &mut level, id.0, bolt
        ));
        let player = &region.players[&id];
        assert_eq!(player.environment.remaining_fire_ticks, before);
        assert_eq!(player.environment.ticks_frozen, 5);
    }
    let bolt = crate::plugin::handle(crate::inbound::PlayerId(bolt));
    assert_eq!(
        *SEEN.lock().unwrap(),
        [
            (
                abi::COMBUST_ARROW,
                100,
                crate::plugin::handle(crate::inbound::PlayerId(uid))
            ),
            (
                abi::COMBUST_FIREBALL,
                100,
                crate::plugin::handle(crate::inbound::PlayerId(uid))
            ),
            (abi::COMBUST_FIRE, 160, 0),
            (abi::COMBUST_LAVA, 300, 0),
            (abi::COMBUST_LIGHTNING, 160, bolt),
            (abi::COMBUST_LIGHTNING, 1, bolt)
        ]
    );
    h.world.plugins.as_ref().unwrap().hooks.disable();
}
