//! A controller and an independent veto plugin. Never hold a lock across an SDK call.
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use bamboo_plugin_test::{Mode, Output, Player, World};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
};

static ACTOR: AtomicU64 = AtomicU64::new(0);
static VETO: AtomicBool = AtomicBool::new(false);
static KEEP: AtomicU64 = AtomicU64::new(0);
static CHANGES: Mutex<Vec<(u64, u64, u64, bool)>> = Mutex::new(Vec::new());
static RETIRED: AtomicBool = AtomicBool::new(false);

fn pen() -> abi::Area {
    abi::Area {
        dimension: 0,
        min: abi::BlockPos { x: 0, y: -64, z: 0 },
        max: abi::BlockPos {
            x: 16,
            y: 64,
            z: 16,
        },
    }
}

mod policy {
    use super::*;
    struct Policy(Api);
    impl Plugin for Policy {
        fn on_load(registrar: &Registrar) -> Result<Self, Status> {
            registrar.event(abi::TARGET_CHANGE, abi::NORMAL, false, 0)?;
            Ok(Self(registrar.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
            if let EventData::TargetChange(change) = event.data {
                let who = change.subject.entity;
                // The subject snapshot is visible, the live row is not reborrowable.
                assert_eq!(self.0.entity_subject(who)?.entity, who);
                assert_eq!(self.0.entity_target(who).unwrap_err(), Status::UNAVAILABLE);
                assert_eq!(
                    self.0.entities_in(pen(), None).unwrap_err(),
                    Status::UNAVAILABLE
                );
                assert_eq!(self.0.clear_entity_target(who), Err(Status::UNAVAILABLE));
                assert_eq!(
                    self.0.set_entity_target(who, change.subject.uuid),
                    Err(Status::UNAVAILABLE)
                );
                let from = change.subject.location;
                assert_eq!(
                    self.0
                        .raycast_entity(
                            from,
                            abi::Location {
                                x: from.x + 1.,
                                ..from
                            },
                            who
                        )
                        .unwrap_err(),
                    Status::UNAVAILABLE
                );
                let keep = KEEP.load(SeqCst);
                let cancel = who == ACTOR.load(SeqCst)
                    && (VETO.load(SeqCst) || (keep != 0 && change.proposed != keep));
                if cancel {
                    assert_eq!(event.set_cancelled(true), Status::OK);
                }
                CHANGES
                    .lock()
                    .unwrap()
                    .push((who, change.previous, change.proposed, cancel));
            }
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Policy, static_when = test);
}

#[derive(Clone, Copy)]
struct Pair {
    zombie: u64,
    control: u64,
    cow: u64,
    health: f32,
    player: abi::Uuid,
}
struct Controller {
    api: Api,
    pair: OnceLock<Pair>,
    remote: OnceLock<(abi::Uuid, abi::Uuid)>,
}

fn spawn(api: Api, p: u64, name: &str, offset: f64) -> Result<u64, Status> {
    let pos = api.player(p)?;
    let kind = api.registry_id(abi::REGISTRY_ENTITY_TYPE, name)?;
    api.spawn_entity(
        kind,
        abi::Location {
            dimension: pos.dimension,
            x: pos.x + offset,
            y: pos.y,
            z: pos.z,
        },
    )
}

fn check_target(
    api: Api,
    actor: u64,
    target: u64,
    kind: u8,
    uuid: abi::Uuid,
) -> Result<(), Status> {
    let current = api.entity_target(actor)?.expect("missing target");
    assert_eq!((current.entity, current.kind), (target, kind));
    assert_eq!((current.uuid.high, current.uuid.low), (uuid.high, uuid.low));
    Ok(())
}
impl Plugin for Controller {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("mark", 0, 0)?;
        Ok(Self {
            api: reg.api(),
            pair: OnceLock::new(),
            remote: OnceLock::new(),
        })
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
        let api = self.api;
        let command = args.trim();
        let player = api.player(p)?.uuid;
        if command == "remote" {
            api.set_game_mode(p, 0)?;
            let cow = spawn(api, p, "minecraft:cow", 2.)?;
            assert!(
                self.remote
                    .set((player, api.entity_subject(cow)?.uuid))
                    .is_ok()
            );
        } else if command == "setup" {
            api.set_game_mode(p, 0)?;
            let zombie = spawn(api, p, "minecraft:zombie", 4.)?;
            let control = spawn(api, p, "minecraft:zombie", -1.05)?;
            let cow = spawn(api, p, "minecraft:cow", 5.25)?;
            api.set_entity_ai(cow, false)?;
            let kind = api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:cow")?;
            let victims = api.entities_in(pen(), Some(kind))?;
            assert_eq!(victims.len(), 1);
            assert_eq!(victims[0].entity, cow);
            let eye = api.player(p)?;
            let start = abi::Location {
                dimension: eye.dimension,
                x: eye.x,
                y: eye.y + 0.75,
                z: eye.z,
            };
            let end = abi::Location {
                x: start.x + 7.,
                ..start
            };
            let first = api
                .raycast_entity(start, end, p)?
                .expect("the zombie is in front");
            assert_eq!(first.subject.entity, zombie);
            assert_eq!(
                api.raycast_entity(start, end, zombie)?
                    .unwrap()
                    .subject
                    .entity,
                cow
            );
            assert!(
                api.raycast_entity(
                    start,
                    abi::Location {
                        x: start.x + 2.,
                        ..end
                    },
                    p
                )?
                .is_none()
            );
            if self.remote.get().is_some() {
                let back = api
                    .raycast_entity(
                        abi::Location {
                            x: start.x + 2.,
                            ..start
                        },
                        abi::Location {
                            x: start.x - 0.75,
                            ..start
                        },
                        0,
                    )?
                    .unwrap();
                assert_eq!(back.subject.entity, p);
                assert_eq!(
                    back.subject.entity_type,
                    api.registry_id(abi::REGISTRY_ENTITY_TYPE, "minecraft:player")?
                );
            }
            let victim = victims[0].uuid;
            let actors = api.entities_in(pen(), None)?;
            assert_eq!(
                actors.iter().map(|s| s.entity).collect::<Vec<_>>(),
                [zombie, control, cow]
            );
            assert_eq!(
                api.entities_in(pen(), Some(-1)).unwrap_err(),
                Status::INVALID
            );
            let mut too_large = pen();
            too_large.max.x = 257;
            assert_eq!(
                api.entities_in(too_large, None).unwrap_err(),
                Status::REFUSED
            );
            let actor = api.entity_subject(zombie)?.uuid;
            ACTOR.store(zombie, SeqCst);
            assert!(
                self.pair
                    .set(Pair {
                        zombie,
                        control,
                        cow,
                        health: api.entity_health(cow)?,
                        player
                    })
                    .is_ok()
            );
            assert!(api.entity_target(zombie)?.is_none());
            assert_eq!(api.entity_target(cow).unwrap_err(), Status::UNAVAILABLE);
            assert_eq!(api.set_entity_target(cow, player), Err(Status::UNAVAILABLE));
            assert_eq!(api.clear_entity_target(cow), Err(Status::UNAVAILABLE));
            assert_eq!(api.set_entity_target(zombie, actor), Err(Status::INVALID));
            assert_eq!(
                api.set_entity_target(zombie, abi::Uuid::default()),
                Err(Status::NOT_FOUND)
            );
            if let Some(&(remote, other)) = self.remote.get() {
                assert_eq!(
                    api.set_entity_target(zombie, remote),
                    Err(Status::NOT_OWNED)
                );
                assert_eq!(api.set_entity_target(zombie, other), Err(Status::NOT_OWNED));
            }
            api.clear_entity_target(zombie)?;
            api.set_entity_target(zombie, player)?;
            api.set_entity_target(zombie, player)?;
            check_target(api, zombie, p, abi::ATTACK_TARGET_PLAYER, player)?;
            VETO.store(true, SeqCst);
            assert_eq!(api.set_entity_target(zombie, victim), Err(Status::REFUSED));
            assert_eq!(api.clear_entity_target(zombie), Err(Status::REFUSED));
            check_target(api, zombie, p, abi::ATTACK_TARGET_PLAYER, player)?;
            VETO.store(false, SeqCst);
            api.set_entity_target(zombie, victim)?;
            check_target(api, zombie, cow, abi::ATTACK_TARGET_MOB, victim)?;
            api.clear_entity_target(zombie)?;
            assert!(api.entity_target(zombie)?.is_none());
            assert!(api.entity_target(control)?.is_none());
            let changes = CHANGES.lock().unwrap().clone();
            assert_eq!(
                changes,
                vec![
                    (zombie, 0, p, false),
                    (zombie, p, cow, true),
                    (zombie, p, 0, true),
                    (zombie, p, cow, false),
                    (zombie, cow, 0, false)
                ]
            );
            api.set_entity_ai(zombie, false)?;
            api.run_on_entity(actor, 1, 1)?;
        } else {
            let &Pair {
                zombie,
                control,
                cow,
                health,
                player: original,
            } = self.pair.get().unwrap();
            match command {
                "verify" => {
                    let victim = api.entity_subject(cow)?.uuid;
                    check_target(api, zombie, cow, abi::ATTACK_TARGET_MOB, victim)?;
                    check_target(api, control, p, abi::ATTACK_TARGET_PLAYER, player)?;
                    let after = api.entity_health(cow)?;
                    assert!(after < health, "cow health {health} -> {after}");
                    assert!(api.health(p)? < 20., "control failed to hurt player");
                    KEEP.store(0, SeqCst);
                    api.set_entity_ai(zombie, false)?;
                    api.set_entity_health(cow, 0.)?;
                    assert!(api.entity_target(zombie)?.is_none());
                    assert_eq!(
                        api.set_entity_target(zombie, victim),
                        Err(Status::NOT_FOUND)
                    );
                    api.clear_entity_target(zombie)?;
                    api.set_game_mode(p, 1)?;
                    assert_eq!(api.set_entity_target(zombie, player), Err(Status::INVALID));
                    api.set_game_mode(p, 0)?;
                    api.set_entity_target(zombie, player)?;
                }
                "left" => {
                    assert!(api.entity_target(zombie)?.is_none());
                    assert_eq!(
                        api.set_entity_target(zombie, original),
                        Err(Status::NOT_FOUND)
                    );
                    api.clear_entity_target(zombie)?;
                    let uuid = api.entity_subject(zombie)?.uuid;
                    api.run_on_entity(uuid, 2, 2)?;
                    api.remove_entity(zombie)?;
                    assert!(api.entity_ai(control)?);
                }
                "foreign" => {
                    let a = abi::Location {
                        dimension: 0,
                        x: 8.5,
                        y: -59.5,
                        z: 8.5,
                    };
                    assert_eq!(
                        api.raycast_entity(a, abi::Location { x: 14.5, ..a }, 0)
                            .unwrap_err(),
                        Status::NOT_OWNED
                    );
                    assert_eq!(api.entities_in(pen(), None).unwrap_err(), Status::NOT_OWNED);
                    assert_eq!(api.entity_target(zombie).unwrap_err(), Status::NOT_OWNED);
                    assert_eq!(api.clear_entity_target(zombie), Err(Status::NOT_OWNED));
                }
                _ => return Err(Status::INVALID),
            }
        }
        api.message(p, command)
    }
    fn on_task(&self, entity: u64, user: u64) -> Result<(), Status> {
        assert_eq!(user, 1);
        let pair = self.pair.get().unwrap();
        assert_eq!(entity, pair.zombie);
        KEEP.store(pair.cow, SeqCst);
        self.api
            .set_entity_target(entity, self.api.entity_subject(pair.cow)?.uuid)?;
        self.api.set_entity_ai(entity, true)
    }
    fn on_retired(&self, user: u64) -> Result<(), Status> {
        assert_eq!(user, 2);
        RETIRED.store(true, SeqCst);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Controller, static_when = test);

fn run(world: &mut World, p: Player, command: &str) {
    assert!(world.command(p, &format!("/mark {command}")));
    world.tick(2);
    assert!(
        world
            .take_output(p)
            .iter()
            .any(|o| matches!(o,Output::SystemMessage{text,..} if text.literal()==Some(command))),
        "command failed: {command}; events {:?}",
        CHANGES.lock().unwrap()
    );
}

#[test]
fn targets_are_owned_cancellable_and_used_by_combat() {
    for mode in [Mode::Lockstep, Mode::ParallelIslands(2)] {
        ACTOR.store(0, SeqCst);
        KEEP.store(0, SeqCst);
        CHANGES.lock().unwrap().clear();
        let dir = tempfile::tempdir().unwrap();
        let mut builder = World::builder().mode(mode);
        unsafe {
            builder.register("controller", dir.path(), bamboo_plugin_v1);
            builder.register("policy", dir.path(), policy::bamboo_plugin_v1);
        }
        let mut world = builder.build().unwrap();
        let alex = world.join("Alex").unwrap();
        let pat = world.join("Pat").unwrap();
        if mode != Mode::Lockstep {
            assert_ne!(world.island(alex), world.island(pat));
            run(&mut world, pat, "remote");
        }
        // Let both clients settle on the floor before spawning the combatants.
        world.tick(70);
        run(&mut world, alex, "setup");
        if mode == Mode::Lockstep {
            world.tick(38);
            run(&mut world, alex, "verify");
            assert!(world.leave(alex));
            world.tick(3);
            run(&mut world, pat, "left");
            world.tick(5);
            assert!(RETIRED.load(SeqCst));
        } else {
            run(&mut world, pat, "foreign");
        }
    }
}
