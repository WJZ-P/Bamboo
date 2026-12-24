//! Two independently registered plugins exercise the same real player and mob.
use bamboo_plugin::{
    Api, Event, EventData, Plugin, Registrar, Status,
    abi::{self, DataTarget as Target},
};
use bamboo_plugin_test::{Mode, Output, Player, World};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering::SeqCst},
};

static COW: AtomicU64 = AtomicU64::new(0);
static EVENTS: Mutex<Vec<u16>> = Mutex::new(Vec::new());

fn bonus(amount: f64) -> abi::AttributeModifier {
    abi::AttributeModifier {
        amount,
        operation: abi::MODIFIER_ADD,
    }
}
mod second {
    use super::*;
    struct Second(Api);
    impl Plugin for Second {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("stackbonus", 0, 0)?;
            reg.command("disablebonus", 0, 1)?;
            reg.event(abi::PLAYER_HURT, abi::HIGH, false, 0)?;
            Ok(Self(reg.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_command(&self, p: u64, _: &str, user: u64) -> Result<(), Status> {
            if user == 1 {
                // 主动停用自己。 / Asks to be disabled.
                return Err(Status::PANICKED);
            }
            let id = self
                .0
                .registry_id(abi::REGISTRY_ATTRIBUTE, "minecraft:max_health")?;
            for t in [Target::player(p), Target::entity(COW.load(SeqCst))] {
                assert_eq!(
                    self.0.attribute_modifier(t, id, "elite").unwrap_err(),
                    Status::NOT_FOUND
                );
                assert_eq!(self.0.clear_attribute_modifiers(t, id)?, 0);
                self.0.set_attribute_modifier(t, id, "elite", bonus(3.))?;
            }
            self.0.message(p, "stackbonus")
        }
        fn on_event(&self, _: &mut Event<'_>, _: u64) -> Result<(), Status> {
            assert_eq!(self.0.event_damage()?, 2.);
            self.0.set_event_damage(3.)
        }
    }
    bamboo_plugin::export_plugin!(Second, static_when = test);
}

struct First(Api);
impl Plugin for First {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("combat", 0, 0)?;
        for kind in abi::PLAYER_HEALTH_CHANGE..=abi::ENTITY_ATTRIBUTE_CHANGE {
            reg.event(kind, abi::NORMAL, false, kind.into())?;
        }
        reg.event(
            abi::PLAYER_HURT,
            abi::NORMAL,
            false,
            abi::PLAYER_HURT.into(),
        )?;
        reg.monitor(abi::PLAYER_HURT, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, event: &mut Event<'_>, user: u64) -> Result<(), Status> {
        let kind = user as u16;
        if kind == abi::PLAYER_HURT {
            let EventData::PlayerHurt(h) = event.data else {
                panic!()
            };
            let info = self.0.damage_source()?;
            assert_eq!((info.original, h.amount, info.editable), (1., 1., 1));
            assert_eq!(
                self.0
                    .registry_key(abi::REGISTRY_DAMAGE_TYPE, info.damage_type)?,
                "minecraft:on_fire"
            );
            assert_eq!(self.0.set_event_damage(f32::NAN), Err(Status::INVALID));
            self.0.set_event_damage(2.)?;
        } else {
            assert_eq!(event.set_cancelled(true), Status::INVALID);
            assert_eq!(self.0.event_damage(), Err(Status::UNAVAILABLE));
            match event.data {
                EventData::EntityFlagsChange(e) => assert_ne!(e.previous, e.current),
                EventData::PlayerHandChange(e) => assert_eq!(e.slot, abi::EQUIP_MAIN_HAND),
                EventData::EntityEquipmentChange(e) => {
                    assert_eq!(e.subject.entity, COW.load(SeqCst));
                    assert_eq!(e.slot, abi::EQUIP_HEAD);
                    assert_eq!((e.previous.count, e.current.count), (0, 1));
                }
                EventData::EntityAttributeChange(e) => {
                    assert_eq!(e.subject.entity, COW.load(SeqCst))
                }
                EventData::PlayerHealthChange(e) => assert_ne!(e.previous, e.current),
                _ => {}
            }
        }
        EVENTS.lock().unwrap().push(kind);
        Ok(())
    }
    fn on_monitor(&self, _: &Event<'_>, _: u64) -> Result<(), Status> {
        assert_eq!(self.0.event_damage()?, 3.);
        // Monitor writes are discarded.
        self.0.set_event_damage(9.)
    }
    fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let api = self.0;
        let command = args.trim();
        let target = Target::player(p);
        let id = api.registry_id(abi::REGISTRY_ATTRIBUTE, "minecraft:max_health")?;
        let cow = COW.load(SeqCst);
        let both = [target, Target::entity(cow)];
        match command {
            "spawn" => {
                api.set_game_mode(p, 0)?;
                let pos = api.player(p)?;
                let cow = api.spawn_entity(
                    api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:cow")?,
                    abi::Location {
                        dimension: pos.dimension,
                        x: pos.x + 2.,
                        y: pos.y,
                        z: pos.z,
                    },
                )?;
                COW.store(cow, SeqCst);
                api.set_entity_ai(cow, false)?;
            }
            "foreign" => {
                assert_eq!(
                    api.attribute(Target::entity(cow), id).unwrap_err(),
                    Status::NOT_OWNED
                );
                assert_eq!(
                    api.set_mob_flag(cow, abi::MOB_SILENT, true),
                    Err(Status::NOT_OWNED)
                );
                assert_eq!(
                    api.set_air_supply(Target::entity(cow), 100),
                    Err(Status::NOT_OWNED)
                );
            }
            "equip" => {
                assert_eq!(api.damage_source().unwrap_err(), Status::UNAVAILABLE);
                assert_eq!(
                    api.attribute(Target::default(), id).unwrap_err(),
                    Status::INVALID
                );
                assert_eq!(api.attribute(target, -1).unwrap_err(), Status::NOT_FOUND);
                for t in both {
                    let a = api.attribute(t, id)?;
                    assert!(a.min <= a.default_base && a.max >= a.default_base);
                    assert_eq!(
                        api.set_attribute_base(t, id, a.max + 1.),
                        Err(Status::INVALID)
                    );
                    api.set_attribute_base(t, id, 30.)?;
                    assert_eq!(
                        api.set_attribute_modifier(t, id, "Bad!", bonus(1.)),
                        Err(Status::INVALID)
                    );
                    assert_eq!(
                        api.set_attribute_modifier(t, id, "bad", bonus(f64::NAN)),
                        Err(Status::INVALID)
                    );
                    api.set_attribute_modifier(t, id, "elite", bonus(1.))?;
                    api.set_attribute_modifier(t, id, "elite", bonus(4.))?;
                    assert_eq!(api.attribute_modifier(t, id, "elite")?.amount, 4.);
                    assert_eq!(api.attribute(t, id)?.value, 34.);
                    for i in 1..32 {
                        api.set_attribute_modifier(t, id, &format!("key{i}"), bonus(0.))?
                    }
                    assert_eq!(
                        api.set_attribute_modifier(t, id, "overflow", bonus(1.)),
                        Err(Status::REFUSED)
                    );
                    assert_eq!(api.clear_attribute_modifiers(t, id)?, 32);
                    api.set_attribute_modifier(t, id, "elite", bonus(4.))?;
                    api.set_air_supply(t, 100)?;
                    assert_eq!(api.air_supply(t)?, 100);
                    api.set_freeze_ticks(t, 72)?;
                    assert_eq!(api.freeze_ticks(t)?, 72);
                    api.set_damage_cooldown(t, 6)?;
                    assert_eq!(api.damage_cooldown(t)?, 6);
                    api.set_fall_distance(t, 1.5)?;
                    assert_eq!(api.fall_distance(t)?, 1.5);
                    api.set_fall_distance(t, 0.)?;
                    assert_eq!(api.set_fire_ticks(t, -1), Err(Status::INVALID));
                    assert_eq!(api.set_freeze_ticks(t, 141), Err(Status::INVALID));
                    assert_eq!(
                        api.set_fall_distance(t, f64::INFINITY),
                        Err(Status::INVALID)
                    );
                    let max =
                        api.registry_id(abi::REGISTRY_ATTRIBUTE, "minecraft:max_absorption")?;
                    api.set_attribute_base(t, max, 4.)?;
                    assert_eq!(api.set_absorption(t, 5.), Err(Status::INVALID));
                    api.set_absorption(t, 2.)?;
                    assert_eq!(api.absorption(t)?, 2.);
                    let eye = api.eye_location(t)?;
                    let bounds = api.entity_bounds(t)?;
                    assert!(bounds.min_y < eye.y && eye.y <= bounds.max_y);
                    api.is_grounded(t)?;
                    assert_eq!(api.hurt_ticks(t)?, 0);
                    assert_eq!(api.last_damage(t)?, 0.);
                }
                api.set_player_exhaustion(p, 2.5)?;
                assert_eq!(api.player_exhaustion(p)?, 2.5);
                assert_eq!(api.set_player_exhaustion(p, 41.), Err(Status::INVALID));
                api.set_experience(
                    p,
                    abi::Experience {
                        level: 3,
                        total: 27,
                        progress: 0.,
                    },
                )?;
                api.set_food(
                    p,
                    abi::Food {
                        level: 18,
                        saturation: 1.,
                    },
                )?;
                api.set_entity_health(cow, 8.)?;
                for flag in [
                    abi::MOB_SILENT,
                    abi::MOB_NO_GRAVITY,
                    abi::MOB_GLOWING,
                    abi::MOB_PERSISTENT,
                    abi::MOB_CAN_PICK_UP_LOOT,
                    abi::MOB_INVULNERABLE,
                ] {
                    api.set_mob_flag(cow, flag, true)?;
                    assert_ne!(api.mob_flags(cow)? & flag, 0);
                }
                assert_eq!(api.set_mob_flag(cow, 3, true), Err(Status::INVALID));
                let head = abi::EQUIP_HEAD;
                assert_eq!(
                    api.set_equipment_drop_chance(cow, 104, 1.),
                    Err(Status::INVALID)
                );
                assert_eq!(
                    api.set_equipment_drop_chance(cow, head, 1.2),
                    Err(Status::INVALID)
                );
                api.set_equipment_drop_chance(cow, head, 2.)?;
                assert_eq!(api.equipment_drop_chance(cow, head)?, 2.);
                api.reset_equipment_drop_chance(cow, head)?;
                assert_eq!(api.equipment_drop_chance(cow, head)?, 0.085);
                let hat = api.registry_id(abi::REGISTRY_ITEM, "minecraft:leather_helmet")?;
                api.write_slot(Target::entity(cow), head, api.new_item(hat, 1)?)?;
                api.set_inventory_slot(p, 0, abi::Item { id: hat, count: 1 })?;
            }
            "check" => {
                for t in both {
                    assert_eq!(api.attribute(t, id)?.value, 37.);
                    api.remove_attribute_modifier(t, id, "elite")?;
                    assert_eq!(api.attribute(t, id)?.value, 33.);
                    assert_eq!(
                        api.remove_attribute_modifier(t, id, "elite"),
                        Err(Status::NOT_FOUND)
                    );
                    api.reset_attribute_base(t, id)?;
                    let a = api.attribute(t, id)?;
                    assert_eq!(a.value, a.default_base + 3.);
                }
            }
            "burn" => {
                api.set_absorption(target, 0.)?;
                api.set_damage_cooldown(target, 0)?;
                api.set_fire_ticks(target, 40)?;
                assert_eq!(api.fire_ticks(target)?, 40);
            }
            "result" => {
                api.set_fire_ticks(target, 0)?;
                assert_eq!(api.health(p)?, 17.);
                assert_eq!(api.last_damage(target)?, 3.);
                assert!(api.hurt_ticks(target)? > 0);
            }
            "clean" => {
                for t in both {
                    let a = api.attribute(t, id)?;
                    assert_eq!(a.value, a.default_base);
                }
            }
            _ => return Err(Status::INVALID),
        }
        api.message(p, command)
    }
}
bamboo_plugin::export_plugin!(First, static_when = test);

fn run(w: &mut World, p: Player, cmd: &str) {
    let input = if cmd == "stackbonus" {
        cmd.to_owned()
    } else {
        format!("combat {cmd}")
    };
    assert!(w.command(p, &input));
    w.tick(2);
    let output = w.take_output(p);
    assert!(
        output
            .iter()
            .any(|o| matches!(o,Output::SystemMessage{text,..} if text.literal()==Some(cmd))),
        "command failed {cmd}, events {:?}",
        EVENTS.lock().unwrap()
    );
}

#[test]
fn combat_and_committed_changes() {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        let tmp = tempfile::tempdir().unwrap();
        let mut builder = World::builder().mode(mode);
        unsafe {
            builder.register("first", tmp.path(), bamboo_plugin_v1);
            builder.register("second", tmp.path(), second::bamboo_plugin_v1);
        }
        let mut w = builder.build().unwrap();
        let p = w.join("Alex").unwrap();
        let other = w.join("Pat").unwrap();
        run(&mut w, p, "spawn");
        if mode != Mode::Lockstep {
            run(&mut w, other, "foreign")
        }
        EVENTS.lock().unwrap().clear();
        run(&mut w, p, "equip");
        let events = EVENTS.lock().unwrap().clone();
        for kind in [
            abi::PLAYER_HAND_CHANGE,
            abi::PLAYER_LEVEL_CHANGE,
            abi::PLAYER_ATTRIBUTE_CHANGE,
            abi::PLAYER_ABSORPTION_CHANGE,
            abi::PLAYER_EXHAUSTION_CHANGE,
            abi::ENTITY_FLAGS_CHANGE,
            abi::ENTITY_HEALTH_CHANGE,
            abi::ENTITY_EQUIPMENT_CHANGE,
            abi::ENTITY_ATTRIBUTE_CHANGE,
        ] {
            assert!(events.contains(&kind), "missing {kind} in {events:?}");
        }
        for kind in [
            abi::PLAYER_HAND_CHANGE,
            abi::ENTITY_EQUIPMENT_CHANGE,
            abi::ENTITY_FLAGS_CHANGE,
        ] {
            assert_eq!(events.iter().filter(|&&k| k == kind).count(), 1);
        }
        run(&mut w, p, "stackbonus");
        run(&mut w, p, "check");
        w.tick(65);
        run(&mut w, p, "burn");
        run(&mut w, p, "result");
        let events = EVENTS.lock().unwrap().clone();
        assert!(
            events.contains(&abi::PLAYER_HEALTH_CHANGE)
                && events.contains(&abi::PLAYER_BURNING_CHANGE)
        );
        if mode != Mode::Lockstep {
            assert!(w.command(p, "disablebonus"));
            w.tick(2);
            run(&mut w, p, "clean");
        }
    }
}
