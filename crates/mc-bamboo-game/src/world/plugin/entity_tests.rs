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
            let region = server.region();
            region.hook_mask = 0;
            region.extended_hooks = Default::default();
            region.entities.hooks = Default::default();
            region.plugins = None;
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
    use mc_bamboo_data::registries::entity_type::{COW, MAGMA_CUBE, PIG, SHEEP, SLIME};
    use std::sync::Mutex;
    const COUNT: IslandLocal<u64> = IslandLocal::new(0);
    const COMMAND_SHEEP: IslandLocal<u64> = IslandLocal::new(1);
    static CALLS: Mutex<Vec<(u64, u64)>> = Mutex::new(Vec::new());
    struct Services(Api);
    impl Plugin for Services {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.command("entities", 0, 0)?;
            reg.event(abi::ENTITY_SPAWN, abi::NORMAL, false, 0)?;
            reg.event(abi::ENTITY_HURT, abi::NORMAL, false, 0)?;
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
            if let EventData::EntityHurt(hit) = e.data
                && hit.subject.entity_type == PIG
                && hit.amount == f32::MAX
            {
                e.set_cancelled(true);
            }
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
                if s.reason == abi::SPAWN_COMMAND && s.subject.entity_type == SHEEP {
                    COMMAND_SHEEP.set(self.0, &(COMMAND_SHEEP.get(self.0)? + 1))?;
                }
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
            if let Some(id) = args.trim().strip_prefix("follow ") {
                let handle = api.entity_by_id(id.parse().map_err(|_| Status::INVALID)?)?;
                return api.run_on_entity(api.entity_subject(handle)?.uuid, 1, 7);
            }
            if let Some(id) = args.trim().strip_prefix("foreign ") {
                let uid: i32 = id.parse().unwrap();
                assert_eq!(api.entity_by_id(uid), Err(Status::NOT_OWNED));
                CALLS.lock().unwrap().push((2, 0));
                return Ok(());
            }
            if args.trim() == "sheep" {
                CALLS.lock().unwrap().push((8, COMMAND_SHEEP.get(api)?));
                return Ok(());
            }
            if args.trim() == "count" {
                CALLS.lock().unwrap().push((4, COUNT.get(api)?));
                return Ok(());
            }
            if args.trim() == "dash" {
                let dash = abi::Velocity {
                    x: 1.5,
                    y: 0.4,
                    z: 0.0,
                };
                api.set_entity_velocity(p, dash)?;
                assert_eq!(api.entity_velocity(p)?, dash);
                return Ok(());
            }
            if args.trim() == "morph" {
                let slime = api.spawn_entity(SLIME, pos)?;
                api.set_entity_type(slime, MAGMA_CUBE)?;
                CALLS.lock().unwrap().push((9, slime));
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
            assert_eq!(api.set_entity_health(cow, 0.0), Err(Status::REFUSED));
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
            if user == 7 {
                CALLS.lock().unwrap().push((7, s.location.dimension));
                return Ok(());
            }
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
            // 换了种类，别处看到的属性也要跟着换，不能还是史莱姆那张表。
            // After a change of type everyone else must see the new attributes too, not the
            // slime's.
            h.request(&guest, PlayRequest::unsigned_command("entities morph"));
            h.tick();
            let (9, morphed) = CALLS.lock().unwrap().pop().unwrap() else {
                panic!("the entity was not changed");
            };
            let region = h.player_region(&guest);
            let row = region.entities.get((morphed - 1) as i32).unwrap();
            let actual = &row.kind.mob().unwrap().attributes;
            let seen = region.entities.public_at((morphed - 1) as i32).unwrap();
            let mc_bamboo_blocks::KindPublic::Mob(public) = &seen.kind else {
                panic!("not a mob: {:?}", seen.kind);
            };
            assert_eq!(seen.kind.entity_type(), MAGMA_CUBE);
            assert_eq!(&public.attributes, actual);
            let slime = mc_bamboo_blocks::entity::Entity::by_mob_type(
                mc_bamboo_blocks::entity::mob::MobType::Slime,
                seen.position,
            );
            assert_ne!(actual, &slime.kind.mob().unwrap().attributes);
            // 玩家的移动由客户端算，速度得发给他本人才动得起来。
            // A player's client computes the movement, so the motion must reach that player.
            guest.take_frames();
            h.request(&guest, PlayRequest::unsigned_command("entities dash"));
            h.tick();
            h.tick();
            let pushed = guest.take_frames().into_iter().any(|frame| {
                frame.id == mc_bamboo_data::packets::play::clientbound::SET_ENTITY_MOTION
                    && mc_bamboo_protocol::codec::Reader::new(&frame.body).varint()
                        == Ok(guest.id.0)
            });
            assert!(pushed, "the pushed player was not told");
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
            use crate::dimension_change::{DimensionTransition, EntityDeparture, TransitTarget};
            use mc_bamboo_core::{ChunkPos, DimId, Vec3};
            let target = Vec3::new(8.5, 64.0, 8.5);
            assert!(h.world.ensure_host(DimId::Nether));
            h.world
                .force_chunk_in(DimId::Nether, ChunkPos::new(0, 0), true);
            for _ in 0..12 {
                h.tick();
            }
            let player = h.player_region(&guest).players.get_mut(&guest.id).unwrap();
            player.is_op = true;
            player.permission_level = 4;
            h.request(
                &guest,
                PlayRequest::unsigned_command("summon sheep 408 64 8"),
            );
            h.tick();
            for client in [&guest, &remote] {
                h.request(client, PlayRequest::unsigned_command("entities sheep"));
                h.tick();
            }
            assert_eq!(
                std::mem::take(&mut *CALLS.lock().unwrap()),
                [(8, 0), (8, 1)]
            );
            let cow = mc_bamboo_blocks::entity::Entity::cow(h.player(&remote).position());
            let uid = h.player_region(&remote).entities.spawn(cow);
            h.request(
                &remote,
                PlayRequest::unsigned_command(format!("entities follow {uid}")),
            );
            h.tick();
            let scheduled = h
                .world
                .master
                .global
                .plugin_timers
                .queue
                .pop_first()
                .unwrap();
            h.world.route_plugin_tasks(vec![scheduled]);
            let get_due = |h: &mut Harness| {
                h.world
                    .islands
                    .get_mut(dest)
                    .unwrap()
                    .region
                    .plugins
                    .as_ref()
                    .unwrap()
                    .due
                    .len()
            };
            assert_eq!(get_due(&mut h), 1);
            let joined = h.world.islands.unify(source);
            h.world.islands.divide(source, joined);
            assert_eq!(get_due(&mut h), 1);
            h.tick();
            assert_eq!(
                std::mem::take(&mut *CALLS.lock().unwrap()),
                [(7, DimId::Overworld.index() as u64)]
            );
            let cow = mc_bamboo_blocks::entity::Entity::cow(h.player(&guest).position());
            let uid = h.player_region(&guest).entities.spawn(cow);
            h.request(
                &guest,
                PlayRequest::unsigned_command(format!("entities follow {uid}")),
            );
            h.tick();
            let r = h.player_region(&guest);
            let row = r.entities.take_row_leaving_dimension(uid).unwrap();
            r.dimension_departures.push(EntityDeparture {
                persistent_data: Default::default(),
                rows: vec![row],
                players: Vec::new(),
                to: DimId::Nether,
                target: TransitTarget::Exact(DimensionTransition::absolute(target, 0.0, 0.0)),
            });
            for _ in 0..20 {
                h.tick();
            }
            assert_eq!(
                std::mem::take(&mut *CALLS.lock().unwrap()),
                [(7, DimId::Nether.index() as u64)]
            );
            h.shut_down();
        }
    }
}

#[test]
fn entity_tasks_wait_for_live_boxes_and_retire_abandoned_rows() {
    use crate::world::tests::Harness;
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::{ChunkPos, Vec3};

    let mut h = Harness::new_with_island_threads(2, false, 0);
    h.world.install_plugins(mc_bamboo_plugin::noop(), false);
    let chunk = ChunkPos::new(0, 0);
    h.ensure_loaded(&[chunk]);
    let uid = h.spawn_entity(Entity::cow(Vec3::new(8.5, 64.0, 8.5)));
    let store = &mut h.region().entities;
    let uuid = store
        .row_at(store.row_of(uid).unwrap())
        .unwrap()
        .public
        .uuid;
    let transfer = store.take_chunk(chunk).unwrap();
    assert!(h.world.pending_entity_task(0, &uuid));
    h.region().entities.insert_chunk(transfer);
    assert_eq!(h.region().entities.uid_by_uuid(&uuid), Some(uid));
    let _lost = h.region().entities.take_row(uid).unwrap();
    assert!(!h.world.pending_entity_task(1, &uuid));
    h.shut_down();
}

mod event_sequence {
    use crate::world::{PlayRequest, tests::Harness};
    use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
    use mc_bamboo_blocks::entity::{
        Entity,
        mob::{MobType, natural},
    };
    use mc_bamboo_core::{ChunkPos, Vec3};
    use std::sync::Mutex;

    #[derive(Debug, Copy, Clone, PartialEq, Eq)]
    struct Entry {
        tick: i64,
        kind: u16,
        subject: u64,
        source: u64,
        detail: i32,
    }
    static LOG: Mutex<Vec<Entry>> = Mutex::new(Vec::new());
    struct Recorder(Api);
    impl Plugin for Recorder {
        fn on_load(r: &Registrar) -> Result<Self, Status> {
            for k in abi::ENTITY_SPAWN..=abi::PLAYER_ATTACK_ENTITY {
                r.event(k, abi::NORMAL, false, 0)?;
            }
            Ok(Self(r.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_event(&self, e: &mut Event<'_>, _: u64) -> Result<(), Status> {
            let (kind, subject, source, detail) = match e.data {
                EventData::EntitySpawn(s) => (abi::ENTITY_SPAWN, s.subject, 0, i32::from(s.reason)),
                EventData::EntityRemove(s) => {
                    (abi::ENTITY_REMOVE, s.subject, 0, i32::from(s.reason))
                }
                EventData::EntityHurt(s) => {
                    (abi::ENTITY_HURT, s.subject, s.attacker, s.damage_type)
                }
                EventData::EntityDeath(s) => {
                    (abi::ENTITY_DEATH, s.subject, s.attacker, s.damage_type)
                }
                EventData::PlayerAttackEntity(s) => {
                    (abi::PLAYER_ATTACK_ENTITY, s.subject, s.player, 0)
                }
                _ => return Ok(()),
            };
            assert!(
                !std::thread::current()
                    .name()
                    .unwrap_or("")
                    .starts_with("bamboo-entity-")
            );
            LOG.lock().unwrap().push(Entry {
                tick: self.0.game_tick()?,
                kind,
                subject: subject.entity,
                source,
                detail,
            });
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Recorder, static_when = test);

    fn scene(threads: usize) -> Harness {
        let mut h = Harness::new_with_island_threads(3, false, 0);
        if let Some(s) = h.world.plugins.take() {
            s.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register("record", std::path::Path::new("."), bamboo_plugin_v1())
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), false);
        h.world
            .master
            .global
            .set_difficulty(crate::world_state::Difficulty::Normal);
        h.world.publish_global();
        h.set_entity_threads(threads);
        h
    }
    fn sequence(threads: usize) -> Vec<Entry> {
        use crate::interaction::level::SERIAL_MELEE_COMMITS;
        let mut h = scene(threads);
        let guest = h.join_and_settle("Guest");
        for _ in 0..21 {
            h.tick();
        }
        let p = h.player(&guest).position();
        let at = ChunkPos::new(2, 0);
        h.ensure_loaded(&[at]);
        h.region().random.source().set_seed(42);
        h.region().entities.set_entity_seeds(7);
        LOG.lock().unwrap().clear();
        {
            let (mut level, ticks) = h.region().block_level();
            let mut w = mc_bamboo_blocks::World::new(&mut level, ticks);
            let params = natural::SpawnParams {
                spawnable_chunk_count: 289 * 4,
                spawn_enemies: false,
                per_player_cap: true,
                respawn_pos: None,
                sea_level: 63,
            };
            let mut state = natural::SpawnState::create(&w, params.spawnable_chunk_count);
            let categories = state.filtered_categories(false, true);
            for _ in 0..3000 {
                natural::spawn_for_chunk(&mut w, at, &mut state, &params, &categories);
                if LOG.lock().unwrap().iter().any(|e| {
                    e.kind == abi::ENTITY_SPAWN && e.detail == i32::from(abi::SPAWN_NATURAL)
                }) {
                    break;
                }
            }
        }
        let mut cow = Entity::cow(p);
        cow.with_mob(|_, m| {
            m.health = 0.1;
            m.no_ai = true;
        });
        let victim = h.spawn_entity(cow);
        let mut cow = Entity::cow(p.add(Vec3::new(4.0, 0.0, 0.0)));
        cow.with_mob(|_, m| m.no_ai = true);
        let other = h.spawn_entity(cow);
        let mut zombie = Entity::by_mob_type(MobType::Husk, p.add(Vec3::new(4.5, 0.0, 0.0)));
        zombie.on_ground = true;
        zombie.with_mob(|_, m| m.target = Some(other));
        let attacker = h.spawn_entity(zombie);
        let player = h.region().players.get_mut(&guest.id).unwrap();
        player.attack_strength_ticker = 100;
        h.request(&guest, PlayRequest::Attack { entity_id: victim });
        SERIAL_MELEE_COMMITS.set(0);
        for _ in 0..23 {
            h.tick();
        }
        assert_eq!(SERIAL_MELEE_COMMITS.get(), 0);
        let entries = std::mem::take(&mut *LOG.lock().unwrap());
        let handle = |id| crate::plugin::handle(crate::inbound::PlayerId(id));
        assert!(
            entries
                .iter()
                .any(|e| e.kind == abi::ENTITY_SPAWN && e.detail == i32::from(abi::SPAWN_NATURAL)),
            "natural admission"
        );
        assert!(
            entries.iter().any(|e| e.kind == abi::ENTITY_HURT
                && e.subject == handle(other)
                && e.source == handle(attacker)),
            "melee: {entries:?}"
        );
        assert!(
            entries
                .iter()
                .any(|e| e.kind == abi::PLAYER_ATTACK_ENTITY && e.subject == handle(victim))
        );
        assert!(entries.iter().any(|e| e.kind == abi::ENTITY_DEATH
            && e.subject == handle(victim)
            && e.source == handle(guest.id.0)));
        assert!(entries.iter().any(|e| e.kind == abi::ENTITY_REMOVE
            && e.subject == handle(victim)
            && e.detail == i32::from(abi::REMOVE_DEATH)));
        h.shut_down();
        entries
    }

    fn player_melee_commits(listen: bool) -> usize {
        use crate::interaction::level::SERIAL_MELEE_COMMITS;
        let mut h = scene(4);
        if !listen {
            h.world.plugins.take().unwrap().hooks.disable();
            h.world
                .install_plugins(mc_bamboo_plugin::parallel_noop(), false);
        }
        let guest = h.join_and_settle("Fighter");
        for _ in 0..21 {
            h.tick();
        }
        let p = h.region().players.get_mut(&guest.id).unwrap();
        p.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
        p.health.invulnerable_time = 0;
        let mut mob =
            Entity::by_mob_type(MobType::Husk, p.position().add(Vec3::new(0.5, 0.0, 0.0)));
        mob.on_ground = true;
        mob.with_mob(|_, m| m.target = Some(guest.id.0));
        h.spawn_entity(mob);
        SERIAL_MELEE_COMMITS.set(0);
        h.tick();
        assert!(h.player(&guest).health.health < 20.0);
        let count = SERIAL_MELEE_COMMITS.get();
        h.shut_down();
        count
    }

    #[test]
    fn ordered_entity_callbacks_and_serial_replay() {
        let exact = sequence(0);
        assert_eq!(exact, sequence(4));
        let parallel = player_melee_commits(false);
        assert!(parallel > 0);
        assert_eq!(player_melee_commits(true), parallel);
        // 直接驱动串行重跑命令，使自伤和判死来自该命令内部。 / Exercise detached self-damage during the serial replay itself.
        use mc_bamboo_blocks::entity::ctx::{self, Command, ThrottlePlan};
        let mut h = scene(4);
        let guest = h.join_and_settle("Replay");
        let p = h.player(&guest).position();
        let id = h.spawn_entity(Entity::cow(p));
        let r = h.region();
        let mut cow = r.entities.take(id).unwrap();
        cow.remaining_fire_ticks = 20;
        cow.with_mob(|_, m| {
            m.health = 1.0;
            m.no_ai = true;
        });
        LOG.lock().unwrap().clear();
        let (mut level, ticks) = r.entity_level();
        let mut w = mc_bamboo_blocks::World::new(&mut level, ticks);
        ctx::apply(
            Command::PlayerMeleeTick(ThrottlePlan::FULL),
            &mut cow,
            &mut w,
        );
        let kinds: Vec<_> = LOG
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.subject == crate::plugin::handle(crate::inbound::PlayerId(id)))
            .map(|e| e.kind)
            .collect();
        assert_eq!(kinds, [abi::ENTITY_HURT, abi::ENTITY_DEATH]);
        r.entities.put(cow);
        h.shut_down();
    }
}

#[test]
fn entity_admission_on_a_precise_island() {
    use crate::world::tests::Harness;
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    use mc_bamboo_core::{ChunkPos, Vec3};
    let mut h = Harness::new(2);
    h.ensure_loaded(&[ChunkPos::new(0, 0)]);
    h.set_entity_threads(0);
    let uid = h.spawn_entity(Entity::by_mob_type(
        MobType::Cow,
        Vec3::new(8.5, -59.0, 8.5),
    ));
    assert!(uid >= 0, "admission returned {uid}");
    let uuid = h.region().entities.get(uid).unwrap().uuid;
    h.tick();
    assert_eq!(h.region().entities.uid_by_uuid(&uuid), Some(uid));
    h.shut_down();
}

#[test]
fn entity_rules_reward_the_killer_and_count_on_the_victims_island() {
    use crate::world::{PlayRequest, tests::Harness};
    use mc_bamboo_blocks::entity::{Entity, mob::MobType};
    for threads in [0, 2] {
        let tmp = crate::world::tests::D6TempDir::new("entity-rules-reward");
        let mut h = Harness::new_islands_with_save(2, &tmp.0, threads);
        if let Some(s) = h.world.plugins.take() {
            s.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register(
                    "entity_rules",
                    std::path::Path::new("."),
                    guard::entity_rules::bamboo_plugin_v1(),
                )
                .unwrap();
        }
        h.world.install_plugins(loader.freeze().unwrap(), true);
        let guest = h.join_and_settle("Guest");
        let away = h.join_and_settle("Away");
        h.move_to(&away, 408.5, 8.5);
        h.receive_all_chunks(&away);
        assert_ne!(
            h.world.islands.island_of_player(guest.id),
            h.world.islands.island_of_player(away.id)
        );
        let p = h.player(&guest).position();
        let r = h.player_region(&guest);
        assert_eq!(
            r.entities.spawn(Entity::by_mob_type(MobType::Phantom, p)),
            -1
        );
        let mut cow = Entity::cow(p);
        cow.with_mob(|_, m| {
            m.health = 0.1;
            m.no_ai = true;
        });
        let victim = r.entities.spawn(cow);
        r.players.get_mut(&guest.id).unwrap().attack_strength_ticker = 100;
        h.request(&guest, PlayRequest::Attack { entity_id: victim });
        for _ in 0..4 {
            h.tick();
        }
        assert!(
            h.player(&guest)
                .inventory
                .slots
                .iter()
                .any(|s| s.item == mc_bamboo_data::items::EMERALD && s.count == 1)
        );
        for (client, expected) in [(&guest, "Island kills: 1"), (&away, "Island kills: 0")] {
            h.request(client, PlayRequest::unsigned_command("islandkills"));
            h.tick();
            assert!(super::tests::has_message(&client.take_frames(), expected));
        }
        h.shut_down();
        drop(h);
        let dir = mc_bamboo_storage::world_dir::WorldDir::new(&tmp.0);
        let bytes = std::fs::read(dir.player_dat(&guest.uuid.to_string())).unwrap();
        let mut reopened = Harness::new_loaded_with_save(2, &tmp.0);
        if let Some(s) = reopened.world.plugins.take() {
            s.hooks.disable();
            reopened.world.master.global.plugin_timers = Default::default();
        }
        let mut loader = mc_bamboo_plugin::Loader::default();
        unsafe {
            loader
                .register(
                    "entity_rules",
                    std::path::Path::new("."),
                    guard::entity_rules::bamboo_plugin_v1(),
                )
                .unwrap();
        }
        reopened
            .world
            .install_plugins(loader.freeze().unwrap(), true);
        let player = reopened.join_uuid_with_data("Guest", guest.uuid, Some(bytes));
        reopened.receive_all_chunks(&player);
        let reward = reopened
            .player(&player)
            .inventory
            .slots
            .iter()
            .find(|item| item.item == mc_bamboo_data::items::EMERALD)
            .unwrap()
            .patch();
        use mc_bamboo_data::registries::data_component_type as c;
        use mc_bamboo_protocol::components::ComponentValue;
        assert!(matches!(reward.get(c::LORE),Some(ComponentValue::Lore(lines)) if lines.len()==1));
        assert!(
            matches!(reward.get(c::CUSTOM_DATA),Some(ComponentValue::CustomData(fields)) if fields.contains(&("PublicBukkitValues".into(),mc_bamboo_nbt::Tag::Compound(vec![("entity_rules:reward".into(),mc_bamboo_nbt::Tag::Byte(1))]))))
        );
        reopened.request(&player, PlayRequest::unsigned_command("islandkills"));
        reopened.tick();
        assert!(super::tests::has_message(
            &player.take_frames(),
            "Player kills: 1"
        ));
        reopened.shut_down();
    }
}

#[test]
fn zombie_targets_without_target_listeners_stay_in_dimension_and_do_not_load_chunks() {
    use crate::world::tests::Harness;
    use mc_bamboo_blocks::entity::{Entity, EntityStore, mob::MobType};
    use mc_bamboo_core::{DimId, Vec3};
    use mc_bamboo_plugin::{Context, abi, abi::Status};

    let mut h = Harness::new_with_island_threads(2, false, 0);
    let hooks = mc_bamboo_plugin::parallel_noop();
    assert!(!hooks.listens(abi::TARGET_CHANGE));
    h.world.install_plugins(hooks, false);
    let guest = h.join_and_settle("Guest");
    let pos = h.player(&guest).position();
    let mut nether = EntityStore::with_ids(h.world.master.entity_ids.clone());
    nether.set_dimension(DimId::Nether);
    let mut remote = nether.prepare(Entity::cow(pos));
    remote.uuid = [42; 16];
    assert!(nether.add(remote) >= 0);
    let target = |bytes| {
        let (high, low) = uuid::Uuid::from_bytes(bytes).as_u64_pair();
        abi::Uuid { high, low }
    };
    let r = h.player_region(&guest);
    let mut spawn = |mob: MobType, n: u8| {
        let mut row = r
            .entities
            .prepare(Entity::by_mob_type(mob, pos.add(Vec3::new(1., 0., 0.))));
        row.uuid = [n; 16];
        let id = r.entities.add(row);
        assert!(id >= 0);
        crate::plugin::handle(crate::inbound::PlayerId(id))
    };
    let actor = spawn(MobType::Zombie, 13);
    let cow = spawn(MobType::Cow, 14);
    let piglin = spawn(MobType::Piglin, 15);
    let chunks = r.chunks.loaded_positions().len();
    crate::plugin::scoped(r, |_, api, _| {
        assert_eq!(api.entity_target(piglin).unwrap_err(), Status::UNAVAILABLE);
        assert_eq!(
            api.change_entity_target(piglin, Some(target([14; 16]))),
            Err(Status::UNAVAILABLE)
        );
        assert_eq!(
            api.change_entity_target(actor, Some(target([42; 16]))),
            Err(Status::NOT_OWNED)
        );
        assert_eq!(
            api.change_entity_target(actor, Some(target([43; 16]))),
            Err(Status::NOT_FOUND)
        );
        api.change_entity_target(actor, Some(target([14; 16])))
            .unwrap();
        let selected = api.entity_target(actor).unwrap();
        assert_eq!(
            (selected.kind, selected.entity),
            (abi::ATTACK_TARGET_MOB, cow)
        );
        api.change_entity_target(actor, None).unwrap();
        assert_eq!(
            api.entity_target(actor).unwrap().kind,
            abi::ATTACK_TARGET_NONE
        );
        api.set_entity_health(actor, 0.).unwrap();
        assert_eq!(api.entity_target(actor).unwrap_err(), Status::NOT_FOUND);
        assert_eq!(
            api.change_entity_target(actor, None),
            Err(Status::NOT_FOUND)
        );
    })
    .unwrap();
    assert_eq!(r.chunks.loaded_positions().len(), chunks);
}

#[test]
fn entity_queries_are_bounded_sorted_and_return_owned_copies() {
    use crate::world::tests::Harness;
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::{ChunkPos, Vec3};
    use mc_bamboo_data::registries::entity_type::{COW, ZOMBIE};
    use mc_bamboo_plugin::{
        Context,
        abi::{self, Status},
    };
    let mut h = Harness::new_with_island_threads(2, true, 0);
    h.world
        .install_plugins(mc_bamboo_plugin::parallel_noop(), false);
    h.ensure_loaded(&[ChunkPos::new(-1, 0), ChunkPos::new(0, 0)]);
    let r = h.region();
    let area = abi::Area {
        dimension: 0,
        min: abi::BlockPos { x: -1, y: 2, z: 0 },
        max: abi::BlockPos { x: 16, y: 3, z: 16 },
    };
    let first = r.entities.spawn(Entity::cow(Vec3::new(15.9, 2.9, 15.9)));
    let second = r.entities.spawn(Entity::cow(Vec3::new(-1., 2., 0.)));
    for pos in [
        Vec3::new(-1.01, 2., 0.),
        Vec3::new(1., 3., 2.),
        Vec3::new(3., 2., 16.),
    ] {
        r.entities.spawn(Entity::cow(pos));
    }
    let chunks = r.chunks.loaded_positions().len();
    crate::plugin::scoped(r, |_, api, _| {
        let rows = api.entities_in(area, Some(COW)).unwrap();
        assert_eq!(
            rows.iter().map(|e| e.entity).collect::<Vec<_>>(),
            [first as u64 + 1, second as u64 + 1]
        );
        assert!(
            rows.iter()
                .all(|s| s.entity_type == COW && s.location.dimension == 0)
        );
        assert_eq!(api.entity_by_uuid(rows[0].uuid).unwrap(), rows[0].entity);
        api.remove_entity(rows[0].entity).unwrap();
        assert_eq!(rows[0].location.x, 15.9);
        assert_eq!(api.entities_in(area, None).unwrap().len(), 1);
        assert!(api.entities_in(area, Some(ZOMBIE)).unwrap().is_empty());
        let mut missing = area;
        missing.max.x = 16 * 14;
        assert_eq!(
            api.entities_in(missing, None).unwrap_err(),
            Status::NOT_OWNED
        );
    })
    .unwrap();
    assert_eq!(r.chunks.loaded_positions().len(), chunks);
    let here = abi::Area {
        min: abi::BlockPos { x: 0, y: 2, z: 0 },
        ..area
    };
    // Two residents in this column are above or outside the query box.
    let start = r.entities.chunk_members(ChunkPos::new(0, 0)).count();
    for i in 1..=4097 - start {
        r.entities
            .spawn(Entity::experience_orb(Vec3::new(6., 2., 6.), 1));
        if [256, 257, 4096 - start, 4097 - start].contains(&i) {
            crate::plugin::scoped(r, |_, api, _| match i {
                256 => assert_eq!(api.entities_in(here, None).unwrap().len(), 256),
                257 => assert_eq!(api.entities_in(here, None).unwrap_err(), Status::REFUSED),
                n if n + start == 4096 => {
                    assert!(api.entities_in(here, Some(ZOMBIE)).unwrap().is_empty())
                }
                _ => assert_eq!(
                    api.entities_in(here, Some(ZOMBIE)).unwrap_err(),
                    Status::REFUSED
                ),
            })
            .unwrap();
        }
    }
}

#[test]
fn entity_rays_stop_at_colliders_and_validate_the_entire_segment() {
    use crate::world::tests::Harness;
    use mc_bamboo_blocks::entity::Entity;
    use mc_bamboo_core::{BlockPos, ChunkPos, Vec3};
    use mc_bamboo_data::blocks;
    use mc_bamboo_plugin::{
        Context,
        abi::{self, Status},
    };
    let mut h = Harness::new_with_island_threads(2, true, 0);
    h.world
        .install_plugins(mc_bamboo_plugin::parallel_noop(), false);
    h.ensure_loaded(&[ChunkPos::new(0, 0)]);
    let r = h.region();
    let start = abi::Location {
        dimension: 0,
        x: 1.5,
        y: 2.5,
        z: 8.5,
    };
    let end = abi::Location { x: 14.5, ..start };
    let spawn = |r: &mut crate::region::Region, x: f64| {
        let id = r.entities.spawn(Entity::cow(Vec3::new(x, 2., 8.5)));
        crate::plugin::handle(crate::inbound::PlayerId(id))
    };
    let far = spawn(r, 11.5);
    let near = spawn(r, 5.5);
    let tied = spawn(r, 5.5);
    let chunks = r.chunks.loaded_positions();
    crate::plugin::scoped(r, |_, api, _| {
        let hit = api.raycast_entity(start, end, 0).unwrap();
        assert_eq!(hit.subject.entity, near);
        assert!((hit.distance - 3.55).abs() < 0.001);
        assert_eq!(hit.point.x, start.x + hit.distance);
        assert_eq!(
            api.raycast_entity(start, end, near).unwrap().subject.entity,
            tied
        );
        assert_eq!(
            api.raycast_entity(end, start, 0).unwrap().subject.entity,
            far
        );
        assert_eq!(
            api.raycast_entity(start, abi::Location { x: 4.9, ..end }, 0)
                .unwrap()
                .subject
                .entity,
            0
        );
        assert_eq!(
            api.raycast_entity(start, start, 0).unwrap_err(),
            Status::INVALID
        );
        assert_eq!(
            api.raycast_entity(start, abi::Location { x: f64::NAN, ..end }, 0)
                .unwrap_err(),
            Status::INVALID
        );
        assert_eq!(
            api.raycast_entity(
                start,
                abi::Location {
                    dimension: 1,
                    ..end
                },
                0
            )
            .unwrap_err(),
            Status::INVALID
        );
        assert_eq!(
            api.raycast_entity(start, abi::Location { x: 65.51, ..end }, 0)
                .unwrap_err(),
            Status::REFUSED
        );
    })
    .unwrap();
    r.chunks.set_block(BlockPos::new(3, 2, 8), blocks::STONE);
    crate::plugin::scoped(r, |_, api, _| {
        assert_eq!(api.raycast_entity(start, end, 0).unwrap().subject.entity, 0);
        // A wall does not turn an out-of-scope query into a misleading miss.
        assert_eq!(
            api.raycast_entity(start, abi::Location { x: 65.5, ..end }, 0)
                .unwrap_err(),
            Status::NOT_OWNED
        );
    })
    .unwrap();
    assert_eq!(r.chunks.loaded_positions(), chunks);
}
