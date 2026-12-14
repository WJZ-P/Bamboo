use super::super::tests::Harness;
use crate::player_effects;
use bamboo_plugin::{Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::{
    World,
    entity::{Entity, mob::effects::EffectInstance},
};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::registries::{
    entity_type,
    mob_effect::{POISON, SPEED},
};
use std::sync::Mutex;

struct Effects;
static CALLS: Mutex<Vec<(i32, u8, i32, i32)>> = Mutex::new(Vec::new());
impl Plugin for Effects {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.event(abi::ENTITY_POTION_EFFECT, abi::NORMAL, false, 0)?;
        Ok(Self)
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        if let EventData::EntityPotionEffect(e) = event.data {
            let mut calls = CALLS.lock().unwrap();
            let veto = match e.action {
                abi::POTION_ADD => {
                    e.subject.entity_type == entity_type::COW && e.proposed.id == POISON
                }
                abi::POTION_UPDATE => e.proposed.amplifier == 2,
                abi::POTION_EXPIRE | abi::POTION_RESTORE => {
                    !calls.iter().any(|(kind, action, _, _)| {
                        *kind == e.subject.entity_type && *action == e.action
                    })
                }
                abi::POTION_CLEAR => e.previous.id == SPEED,
                abi::POTION_REMOVE => e.subject.entity_type == entity_type::COW,
                _ => panic!(),
            };
            calls.push((
                e.subject.entity_type,
                e.action,
                e.previous.id,
                e.proposed.id,
            ));
            if veto {
                assert_eq!(event.set_cancelled(true), Status::OK);
            }
        }
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Effects, static_when = test);
#[test]
fn potion_changes_veto_before_mutation_and_retry_hidden_layers_and_expiry() {
    let mut h = Harness::new(2);
    let id = h.join_and_settle("Ash").id;
    super::install_fixture(&mut h, bamboo_plugin_v1);
    let r = h.region();
    assert!(player_effects::give(r, id, EffectInstance::new(SPEED, 601)));
    player_effects::tick(r);
    assert_eq!(CALLS.lock().unwrap().len(), 1);
    assert!(!player_effects::give(
        r,
        id,
        EffectInstance::with_amplifier(SPEED, 1, 2)
    ));
    assert_eq!(r.players[&id].effects.get(SPEED).unwrap().duration, 600);
    assert!(player_effects::give(
        r,
        id,
        EffectInstance::with_amplifier(SPEED, 1, 1)
    ));
    player_effects::tick(r);
    assert_eq!(r.players[&id].effects.amplifier(SPEED), Some(1));
    player_effects::tick(r);
    assert_eq!(r.players[&id].effects.amplifier(SPEED), Some(0));
    assert_eq!(r.players[&id].effects.get(SPEED).unwrap().duration, 598);
    assert!(player_effects::give(r, id, EffectInstance::new(POISON, 99)));
    assert!(player_effects::clear(r, id, None));
    assert!(!r.players[&id].effects.has(POISON));
    assert!(player_effects::clear(r, id, Some(SPEED)));
    let cow = r.entities.spawn(Entity::cow(Vec3::new(9.5, -60., 8.5)));
    {
        let (mut level, ticks) = r.block_level();
        let mut world = World::new(&mut level, ticks);
        assert!(!world.add_mob_effect(cow, EffectInstance::new(POISON, 100)));
        world.give_mob_effect(cow, EffectInstance::new(SPEED, 1));
        assert!(!world.clear_mob_effects(cow, Some(SPEED)));
    }
    for expected in [true, false] {
        r.advance_tick();
        r.block_ticks.set_time(r.tick.game_time());
        assert!(!crate::interaction::run_entity_ticks_with_mode(4, r, None).1);
        let mob = r.entities.get(cow).unwrap();
        let effects = &mob.kind.mob().unwrap().effects;
        assert!(!effects.has(POISON));
        assert_eq!(effects.has(SPEED), expected);
    }
    let player = entity_type::PLAYER;
    let cow = entity_type::COW;
    assert_eq!(
        *CALLS.lock().unwrap(),
        [
            (player, abi::POTION_ADD, -1, SPEED),
            (player, abi::POTION_UPDATE, SPEED, SPEED),
            (player, abi::POTION_UPDATE, SPEED, SPEED),
            (player, abi::POTION_RESTORE, SPEED, SPEED),
            (player, abi::POTION_RESTORE, SPEED, SPEED),
            (player, abi::POTION_ADD, -1, POISON),
            (player, abi::POTION_CLEAR, SPEED, -1),
            (player, abi::POTION_CLEAR, POISON, -1),
            (player, abi::POTION_REMOVE, SPEED, -1),
            (cow, abi::POTION_ADD, -1, POISON),
            (cow, abi::POTION_ADD, -1, SPEED),
            (cow, abi::POTION_REMOVE, SPEED, -1),
            (cow, abi::POTION_EXPIRE, SPEED, -1),
            (cow, abi::POTION_EXPIRE, SPEED, -1),
        ]
    );
}
