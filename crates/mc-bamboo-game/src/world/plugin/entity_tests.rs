#[test]
fn entity_listener_mask_selects_the_world_random_stream() {
    use crate::world::tests::Harness;
    use mc_bamboo_blocks::BlockState;
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{MobType, nbt},
    };
    use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
    use mc_bamboo_data::blocks;

    fn run(threads: usize, hooks: Option<mc_bamboo_plugin::HookTable>) -> (i64, i64, bool) {
        let mut server = Harness::new_with_island_threads(2, false, 0);
        if let Some(hooks) = hooks {
            server.world.install_plugins(hooks, false);
        } else {
            server.region().hook_mask = 0;
            server.region().plugins = None;
        }
        server.ensure_loaded(&[ChunkPos::new(0, 0)]);
        let region = server.region();
        region.entities.set_entity_seeds(7);
        let pos = Vec3::new(8.5, -59.0, 8.5);
        let mut mob = Entity::by_mob_type(MobType::CopperGolem, pos);
        mob.with_mob(|_, mob| mob.no_ai = true);
        let uid = region.entities.spawn(mob);
        region.random.source().set_seed(42);
        let shoot = BlockPos::new(10, 70, 10);
        region.chunks.set_block(shoot.below(), blocks::DIRT);
        region.chunks.set_block(shoot, blocks::BAMBOO_SAPLING);
        let mut saved_weather_tick = 0;
        for _ in 0..2 {
            region.advance_tick();
            region.block_ticks.set_time(region.tick.game_time());
            crate::interaction::run_entity_ticks(threads, region, None);
            let entity = region.entities.get(uid).unwrap();
            let tag = nbt::write_mob(&entity.split()).unwrap();
            let mut from_disk = Entity::by_mob_type(MobType::CopperGolem, pos);
            nbt::load_into(&mut from_disk, &tag).unwrap();
            saved_weather_tick = from_disk
                .kind
                .mob()
                .unwrap()
                .copper_golem
                .next_weathering_tick;
            assert!(saved_weather_tick > 0);
        }
        region.advance_tick();
        region.block_ticks.set_time(region.tick.game_time());
        let seed = region.random.source().seed();
        let (mut level, ticks) = region.block_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        BlockState(blocks::BAMBOO_SAPLING).random_tick(&mut world, shoot);
        let grew = world.block_state(shoot.above()).is(blocks::BAMBOO);
        (seed, saved_weather_tick, grew)
    }

    let precise = run(0, None);
    let parallel = run(4, None);
    assert_eq!(precise, (204790973191750, 550582, true));
    assert_eq!(parallel, (25214903879, 530312, false));
    assert_eq!(run(4, Some(mc_bamboo_plugin::noop())), precise);
    assert_eq!(run(4, Some(mc_bamboo_plugin::parallel_noop())), parallel);
}

mod entity_services {
    use crate::world::{PlayRequest, tests::Harness};
    use bamboo_plugin::{Api, Event, EventData, IslandLocal, Plugin, Registrar, Status, abi};
    use mc_bamboo_data::registries::entity_type::{COW, PIG, SHEEP};
    use std::sync::Mutex;
    const COUNT: IslandLocal<u64> = IslandLocal::new(0);
    static CALLS: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
    struct Services(Api);
    impl Plugin for Services {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("entities", 0, 0)?;
            reg.event(abi::ENTITY_SPAWN, abi::NORMAL, false, 0)?;
            reg.monitor(abi::ENTITY_REMOVE, false, 0)?;
            Ok(Self(reg.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_event(&self, e: &mut Event<'_>, _: u64) -> Result<(), Status> {
            if let EventData::EntitySpawn(s) = e.data {
                assert_eq!(self.0.entity_by_uuid(s.subject.uuid)?, s.subject.entity);
                assert_eq!(
                    self.0.entity_subject(s.subject.entity)?.entity_type,
                    s.subject.entity_type
                );
                assert_eq!(
                    self.0.remove_entity(s.subject.entity),
                    Err(Status::UNAVAILABLE)
                );
                if s.reason == abi::SPAWN_SUMMON && s.subject.entity_type == SHEEP {
                    e.set_cancelled(true);
                }
            }
            Ok(())
        }
        fn on_command(&self, p: u64, args: &str, _: u64) -> Result<(), Status> {
            let api = self.0;
            let player = api.player(p)?;
            let pos = abi::Location {
                dimension: player.dimension,
                x: player.x,
                y: player.y,
                z: player.z,
            };
            if let Some(id) = args.trim().strip_prefix("foreign ") {
                let uid: i32 = id.parse().unwrap();
                assert_eq!(api.entity_by_id(uid), Err(Status::NOT_OWNED));
                CALLS.lock().unwrap().push((2, 0));
                return Ok(());
            }
            if args.trim() == "count" {
                CALLS.lock().unwrap().push((4, COUNT.get(api)?));
                return Ok(());
            }
            let cow = api.spawn_entity(COW, pos)?;
            let info = api.entity_subject(cow)?;
            assert_eq!(info.entity_type, COW);
            assert_eq!(api.entity_by_uuid(info.uuid)?, cow);
            assert_eq!(api.entity_by_id((cow - 1) as i32)?, cow);
            assert_eq!(api.spawn_entity(SHEEP, pos), Err(Status::REFUSED));
            api.set_entity_type(cow, PIG)?;
            assert_eq!(api.entity_subject(cow)?.entity_type, PIG);
            api.set_entity_position(
                cow,
                abi::Location {
                    x: pos.x + 0.5,
                    ..pos
                },
            )?;
            assert_eq!(api.entity_subject(cow)?.location.x, pos.x + 0.5);
            api.set_entity_velocity(
                cow,
                abi::Velocity {
                    x: 0.25,
                    y: 0.0,
                    z: 0.0,
                },
            )?;
            assert_eq!(api.entity_velocity(cow)?.x, 0.25);
            api.set_entity_health(cow, 3.0)?;
            assert_eq!(api.entity_health(cow)?, 3.0);
            api.set_entity_name(cow, r#""Moss""#)?;
            assert!(api.entity_name(cow)?.contains("Moss"));
            api.set_entity_tag(cow, "green", 1)?;
            assert_eq!(api.entity_tags(cow)?, r#"["green"]"#);
            api.set_entity_tag(cow, "green", 0)?;
            assert_eq!(api.entity_tags(cow)?, "[]");
            let vehicle = api.spawn_entity(COW, pos)?;
            api.ride_entity(cow, vehicle)?;
            assert_eq!(api.ride_entity(vehicle, cow), Err(Status::REFUSED));
            api.ride_entity(cow, 0)?;
            api.remove_entity(vehicle)?;
            assert!(api.entity_subject(vehicle).is_err());
            let a = api.island_random()?;
            assert_ne!(api.island_random()?, a);
            COUNT.set(api, &(COUNT.get(api)? + 1))?;
            api.run_on_entity(info.uuid, 12, 3)?;
            CALLS.lock().unwrap().push((1, cow));
            Ok(())
        }
        fn on_task(&self, p: u64, user: u64) -> Result<(), Status> {
            let s = self.0.entity_subject(p)?;
            CALLS.lock().unwrap().push((user, s.location.x as u64));
            self.0.run_on_entity(s.uuid, 1, 5)?;
            self.0.remove_entity(p)
        }
        fn on_retired(&self, user: u64) -> Result<(), Status> {
            CALLS.lock().unwrap().push((user, 0));
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Services, static_when = test);

    #[test]
    fn entity_services_follow_the_row_and_observe_island_ownership() {
        for threads in [0, 2] {
            let mut h = Harness::new_islands(2, threads);
            if let Some(session) = h.world.plugins.take() {
                session.hooks.disable();
                h.world.master.global.plugin_timers = Default::default();
            }
            let mut loader = mc_bamboo_plugin::Loader::default();
            unsafe {
                loader
                    .register("entities", std::path::Path::new("."), bamboo_plugin_v1())
                    .unwrap();
            }
            h.world.install_plugins(loader.freeze().unwrap(), true);
            let guest = h.join_and_settle("Guest");
            let remote = h.join_and_settle("Remote");
            h.move_to(&remote, 408.5, 8.5);
            h.receive_all_chunks(&remote);
            let source = h.world.islands.island_of_player(guest.id).unwrap();
            let dest = h.world.islands.island_of_player(remote.id).unwrap();
            assert_ne!(source, dest);
            h.request(&guest, PlayRequest::unsigned_command("entities"));
            h.tick();
            let results = CALLS.lock().unwrap().clone();
            assert_eq!(results.len(), 1, "{results:?}");
            let uid = (results[0].1 - 1) as i32;
            h.request(
                &remote,
                PlayRequest::unsigned_command(format!("entities foreign {uid}")),
            );
            h.tick();
            h.request(&remote, PlayRequest::unsigned_command("entities count"));
            h.tick();
            h.request(&guest, PlayRequest::unsigned_command("entities count"));
            h.tick();
            let mut row = h
                .world
                .islands
                .get_mut(source)
                .unwrap()
                .region
                .entities
                .take_row(uid)
                .unwrap()
                .into_entity();
            row.teleport_preserving_motion(h.player(&remote).position());
            h.world
                .islands
                .get_mut(dest)
                .unwrap()
                .region
                .entities
                .insert_row_preserving(row.split());
            for _ in 0..18 {
                h.tick();
            }
            let calls = std::mem::take(&mut *CALLS.lock().unwrap());
            assert_eq!(&calls[1..4], &[(2, 0), (4, 0), (4, 1)]);
            assert_eq!(calls.len(), 6, "{calls:?}");
            assert_eq!(calls[4].0, 3);
            assert!(calls[4].1 >= 400);
            assert_eq!(calls[5], (5, 0));
            h.shut_down();
        }
    }
}
