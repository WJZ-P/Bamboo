//! 各组分开装载，以便逐组测试禁用和租约失效。 / Load each group separately for disable and lease tests.
use super::*;
use mc_bamboo_blocks::{
    World,
    entity::mob::{DamageKind, DamageSource, effects::EffectInstance},
};
use mc_bamboo_data::registries::mob_effect::SPEED;
use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Record(u16, u64, i32, bool);
type Entry = extern "C" fn() -> *const abi::PluginDescriptor;

macro_rules! listener {
    ($($kind:ident),+) => {
        static MODE: Mutex<Mode> = Mutex::new(Mode::Check);
        static TRACE: Mutex<Vec<Record>> = Mutex::new(Vec::new());
        struct Observe(Api);
        impl Plugin for Observe {
            fn on_load(reg: &Registrar) -> Result<Self, Status> {
                for kind in [$(abi::$kind),+] {
                    reg.event(kind, abi::NORMAL, false, kind.into())?;
                }
                Ok(Self(reg.api()))
            }
            fn on_enable(&self) -> Status {
                Status::OK
            }
            fn on_disable(&self) -> Status {
                Status::OK
            }
            fn on_event(&self, e: &mut Event<'_>, kind: u64) -> Result<(), Status> {
                let mode = *MODE.lock().unwrap();
                let (s, value, veto) = inspect(self.0, e);
                let first = {
                    let mut log = TRACE.lock().unwrap();
                    log.push(Record(kind as u16, s.entity, value, e.cancelled()));
                    log.len() == 1
                };
                if mode == Mode::Fail {
                    panic!("listener failure")
                }
                if mode == Mode::Check {
                    if first {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Access(self.0).check(s)?;
                }
                if mode == Mode::Veto && veto {
                    assert_eq!(e.set_cancelled(!e.cancelled()), Status::OK);
                }
                Ok(())
            }
        }
        bamboo_plugin::export_plugin!(Observe, static_when = test);
        #[test]
        fn ordered_events_match_across_workers_and_survive_callback_failure() {
            exercise(bamboo_plugin_v1, &MODE, &TRACE, scene);
        }
    };
}

fn exercise(
    entry: Entry,
    mode: &Mutex<Mode>,
    trace: &Mutex<Vec<Record>>,
    scene: fn(&mut Harness, usize, Mode, &Mutex<Vec<Record>>),
) {
    for action in [
        Mode::Check,
        Mode::Veto,
        Mode::Disable,
        Mode::Expired,
        Mode::Fail,
    ] {
        let mut reference = None;
        for workers in [0, 1, 2, 4, 7] {
            let fault = !matches!(action, Mode::Check | Mode::Veto);
            if fault && workers != 4 {
                continue;
            }
            *mode.lock().unwrap() = action;
            trace.lock().unwrap().clear();
            let mut h = Harness::new_with_island_threads(2, false, 0);
            h.ensure_loaded(&[ChunkPos::new(0, 0)]);
            super::super::install_fixture(&mut h, entry);
            if action == Mode::Disable {
                h.world.plugins.as_ref().unwrap().hooks.disable();
            }
            let r = h.region();
            if action == Mode::Expired {
                let lease = Arc::new(mc_bamboo_plugin::Lease::default());
                lease.revoke();
                r.plugins.as_ref().unwrap().bridge.set_lease(lease);
            }
            r.entities.set_entity_seeds(1234);
            scene(&mut h, workers, action, trace);
            let calls = trace.lock().unwrap().clone();
            match action {
                Mode::Fail => assert_eq!(calls.len(), 1),
                Mode::Disable | Mode::Expired => assert!(calls.is_empty()),
                _ => {
                    assert!(!calls.is_empty());
                    if workers > 0 {
                        let result = (calls, h.region().entities.iter().collect::<Vec<_>>());
                        assert_eq!(
                            &result,
                            reference.get_or_insert_with(|| result.clone()),
                            "workers {workers}"
                        );
                    }
                }
            }
            assert_eq!(
                h.world.plugins.as_ref().unwrap().hooks.plugins()[0].disabled(),
                action == Mode::Fail
            );
            h.shut_down();
        }
    }
}

mod combat {
    use super::*;
    listener!(
        ENTITY_HURT,
        ENTITY_DEATH,
        ENTITY_RESURRECT,
        ENTITY_POTION_EFFECT,
        ENTITY_KNOCKBACK,
        ENTITY_DROP_ITEM
    );
    fn inspect(_: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        match e.data {
            EventData::EntityHurt(x) => (x.subject, x.damage_type, false),
            EventData::EntityDeath(x) => (x.subject, x.damage_type, false),
            EventData::EntityResurrect(x) => {
                assert_eq!(e.cancelled(), x.hand == abi::RESURRECT_NO_HAND);
                (x.subject, x.item_id, true)
            }
            EventData::EntityPotionEffect(x) => {
                if x.action == abi::POTION_RESTORE {
                    assert_eq!(
                        (
                            x.previous.id,
                            x.previous.amplifier,
                            x.proposed.id,
                            x.proposed.amplifier
                        ),
                        (SPEED, 2, SPEED, 0)
                    );
                }
                (x.subject, x.action.into(), x.action == abi::POTION_RESTORE)
            }
            EventData::EntityKnockback(x) => (x.subject, 0, true),
            EventData::EntityDropItem(x) => (x.subject, x.item_id, true),
            _ => unreachable!(),
        }
    }

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        let r = h.region();
        let mut ids = Vec::new();
        for i in 0..96 {
            let mut e = Entity::cow(Vec3::new(
                1.5 + (i % 12) as f64,
                -59.,
                1.5 + (i / 12) as f64,
            ));
            e.remaining_fire_ticks = if i % 3 == 0 { 0 } else { 20 };
            e.with_mob(|_, m| {
                m.no_ai = true;
                if i % 3 == 0 {
                    m.effects.add(EffectInstance::new(SPEED, 30));
                    m.effects.add(EffectInstance::with_amplifier(SPEED, 1, 2));
                } else {
                    m.health = 1.;
                    if i % 3 == 1 {
                        m.equipment.set(
                            EquipmentSlot::OffHand,
                            ItemStack::new(items::TOTEM_OF_UNDYING, 1),
                        );
                    }
                }
            });
            ids.push(r.entities.spawn(e));
        }
        assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
        let veto = mode == Mode::Veto;
        for (i, uid) in ids.into_iter().enumerate() {
            let e = r.entities.get(uid).unwrap();
            let m = e.kind.mob().unwrap();
            match i % 3 {
                0 => assert_eq!(m.effects.amplifier(SPEED), Some(if veto { 2 } else { 0 })),
                1 => assert_eq!(m.health == 0., veto),
                _ => assert_eq!(m.health != 0., veto),
            }
        }
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let p = Vec3::new(8., -59., 12.);
        let mut attacker = Entity::cow(p);
        attacker.with_mob(|_, m| {
            m.health = 1.;
        });
        let cow = r.entities.spawn(attacker);
        let guardian = r.entities.spawn(Entity::by_mob_type(
            MobType::Guardian,
            p.add(Vec3::new(2., 0., 0.)),
        ));
        let mut source = DamageSource::environment(DamageKind::MobAttack);
        source.direct = Some(cow);
        source.attacker = Some(cow);
        source.position = Some(p);
        let start = trace.lock().unwrap().len();
        {
            let (mut level, ticks) = r.entity_level();
            let mut world = World::new(&mut level, ticks);
            assert!(world.hurt_mob(guardian, source, 1.));
            assert!(world.knockback_mob(guardian, 0.6, 1., 0.));
        }
        assert_eq!(
            r.entities.get(guardian).unwrap().delta == Vec3::default(),
            veto
        );
        let log = trace.lock().unwrap();
        let hits = &log[start..];
        let id = cow as u64 + 1;
        let index = |k, u| hits.iter().position(|x| x.0 == k && x.1 == u).unwrap();
        let hit = index(abi::ENTITY_HURT, id);
        assert_eq!(
            hits[hit].2,
            mc_bamboo_data::damage_type_id(&DamageKind::Thorns.name()).unwrap()
        );
        let save = index(abi::ENTITY_RESURRECT, id);
        let hurt = index(abi::ENTITY_HURT, guardian as u64 + 1);
        assert!(hurt < hit && hit < save);
        if !veto {
            let death = index(abi::ENTITY_DEATH, id);
            let drop = index(abi::ENTITY_DROP_ITEM, id);
            assert!(
                save < death
                    && death < drop
                    && drop < index(abi::ENTITY_KNOCKBACK, guardian as u64 + 1)
            );
        } else {
            assert!(
                !hits
                    .iter()
                    .any(|x| x.0 == abi::ENTITY_DEATH || x.0 == abi::ENTITY_DROP_ITEM)
            );
        }
    }
}

mod impact {
    use super::*;
    use mc_bamboo_blocks::entity::{EntityKind, small_fireball::SmallFireball};
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;
    listener!(PROJECTILE_HIT, EXPLOSION_PRIME, ENTITY_COMBUST, ENTITY_HURT);

    fn inspect(api: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        match e.data {
            EventData::EntityHurt(x) => (x.subject, x.damage_type, x.subject.location.z == 6.5),
            EventData::EntityCombust(x) => {
                assert_eq!(
                    x.ticks,
                    if x.cause == abi::COMBUST_ARROW {
                        100
                    } else {
                        20
                    }
                );
                (
                    x.subject,
                    x.cause.into(),
                    x.subject.location.z == 4.5 || x.cause == abi::COMBUST_PROJECTILE,
                )
            }
            EventData::ProjectileHit(x) => (
                x.subject,
                x.target as i32,
                x.subject.location.z == 2.5 || x.face >= 0,
            ),
            EventData::ExplosionPrime(x) => {
                assert_eq!((x.power, x.fire), (4., 0));
                (api.entity_subject(x.source).unwrap(), 0, true)
            }
            _ => unreachable!(),
        }
    }

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        let r = h.region();
        let mut pairs = Vec::new();
        for z in [2.5, 4.5, 6.5] {
            let mut cow = Entity::cow(Vec3::new(4.5, -59., z));
            cow.remaining_fire_ticks = 7;
            cow.with_mob(|_, m| m.no_ai = true);
            let target = r.entities.spawn(cow);
            let mut arrow = Entity::arrow(Vec3::new(1.5, -58., z));
            arrow.delta.x = 4.;
            arrow.remaining_fire_ticks = 100;
            pairs.push((r.entities.spawn(arrow), target));
        }
        let mut balls = Vec::new();
        for i in 0..72 {
            let pos = Vec3::new(3.5, -48. + (i / 12) as f64, 1.5 + (i % 12) as f64);
            let mut ball = Entity::new(
                EntityKind::SmallFireball(Box::new(SmallFireball::new(&ItemStack::empty()))),
                pos,
            );
            ball.delta.x = 1.0;
            if i == 71 {
                r.chunks.set_block(BlockPos::new(4, -43, 12), blocks::STONE);
            }
            balls.push(r.entities.spawn(ball));
        }
        let chain = BlockPos::new(12, -59, 13);
        r.chunks.set_block(chain, blocks::TNT);
        let mut tnt = Entity::primed_tnt(Vec3::new(11.5, -58.5, 13.5), 0.);
        tnt.delta = Vec3::default();
        let EntityKind::Tnt(data) = &mut tnt.kind else {
            unreachable!()
        };
        data.fuse = 1;
        let source = r.entities.spawn(tnt);
        assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
        let veto = mode == Mode::Veto;
        assert!(r.entities.get(source).is_none());
        let spawned = r
            .entities
            .iter()
            .filter(|e| matches!(e.kind, EntityKind::Tnt(_)))
            .count();
        assert_eq!(spawned, usize::from(!veto));
        assert_eq!(r.entities.get(balls[71]).is_some(), veto);
        for id in &balls[..71] {
            assert_eq!(
                r.entities.get(*id).unwrap().remaining_fire_ticks == 20,
                !veto
            );
        }
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let log = trace.lock().unwrap();
        assert_eq!(
            log.iter()
                .filter(|x| x.0 == abi::EXPLOSION_PRIME && x.1 == source as u64 + 1)
                .count(),
            1
        );
        for (i, (arrow, cow)) in pairs.into_iter().enumerate() {
            let hits = log
                .iter()
                .filter(|x| x.1 == arrow as u64 + 1 || x.1 == cow as u64 + 1)
                .map(|x| x.0)
                .collect::<Vec<_>>();
            if veto && i == 0 {
                assert_eq!(hits, [abi::PROJECTILE_HIT]);
            } else {
                assert_eq!(
                    hits,
                    [abi::PROJECTILE_HIT, abi::ENTITY_COMBUST, abi::ENTITY_HURT]
                );
            }
            let victim = r.entities.get(cow).unwrap();
            assert_eq!(victim.remaining_fire_ticks, if veto { 6 } else { 100 });
            assert_eq!(victim.kind.mob().unwrap().health == 10., veto && i != 1);
        }
    }
}

mod lifecycle {
    use super::*;
    use mc_bamboo_blocks::entity::EntityKind;
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::{blocks, registries::entity_type};
    listener!(ENTITY_SPAWN, ENTITY_REMOVE);

    fn inspect(_: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        match e.data {
            EventData::EntitySpawn(x) => (
                x.subject,
                x.reason.into(),
                x.reason == abi::SPAWN_CONVERSION,
            ),
            EventData::EntityRemove(x) => {
                if x.subject.entity_type == entity_type::TNT {
                    assert!(x.subject.location.y < -38.5);
                }
                (x.subject, x.reason.into(), false)
            }
            _ => unreachable!(),
        }
    }

    /// 精确驱动的 27、28 序列，每种模式先于并行驱动记录。
    /// Spawn and removal reports from the precise drive, recorded first in each mode.
    static PRECISE: Mutex<Vec<Record>> = Mutex::new(Vec::new());

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        run(h, workers, mode, trace);
        if matches!(mode, Mode::Check | Mode::Veto) {
            let calls = trace.lock().unwrap().clone();
            let mut precise = PRECISE.lock().unwrap();
            if workers == 0 {
                *precise = calls;
            } else {
                assert_eq!(calls, *precise, "workers {workers}");
            }
        }
        if workers == 4 && mode == Mode::Check {
            let mut plain = Harness::new_with_island_threads(2, false, 0);
            plain.ensure_loaded(&[ChunkPos::new(0, 0)]);
            if let Some(session) = plain.world.plugins.take() {
                session.hooks.disable();
            }
            let r = plain.region();
            r.hook_mask = 0;
            r.extended_hooks = Default::default();
            r.plugins = None;
            r.entities.hooks = Default::default();
            r.entities.set_entity_seeds(1234);
            run(&mut plain, workers, Mode::Disable, &Mutex::new(Vec::new()));
            let state = |h: &mut Harness| {
                let r = h.region();
                (
                    r.entities.iter().collect::<Vec<_>>(),
                    r.random.source().seed(),
                    r.entities.next_entity_seed(),
                )
            };
            assert_eq!(state(h), state(&mut plain));
            plain.shut_down();
        }
    }

    fn run(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        h.world
            .master
            .global
            .set_difficulty(crate::world_state::Difficulty::Normal);
        h.world.publish_global();
        let r = h.region();
        r.random.source().set_seed(42);
        let hooks = std::mem::take(&mut r.entities.hooks);
        let mut tadpole = Entity::by_mob_type(MobType::Tadpole, Vec3::new(2.5, -59., 1.5));
        tadpole.with_mob(|_, m| m.tadpole_age = 23999);
        let original = r.entities.spawn(tadpole);
        let uuid = r.entities.get(original).unwrap().uuid;
        let rider = r.entities.spawn(Entity::cow(Vec3::new(2.5, -58., 1.5)));
        {
            let (mut level, ticks) = r.entity_level();
            assert!(World::new(&mut level, ticks).start_riding_with_limit(rider, original, 1));
        }
        for y in -59..=-57 {
            r.chunks.set_block(BlockPos::new(6, y, 1), blocks::WATER);
        }
        let mut husk = Entity::by_mob_type(MobType::Husk, Vec3::new(6.5, -59., 1.5));
        husk.with_mob(|_, m| m.drown_conversion.start(0));
        let husk = r.entities.spawn(husk);
        let mut cube = Entity::by_mob_type(MobType::Slime, Vec3::new(10.5, -59., 2.5));
        cube.with_mob(|_, m| {
            m.cube.size = 4;
            m.health = 0.;
            m.dead = true;
            m.death_time = 19;
        });
        let cube = r.entities.spawn(cube);
        let mut dying = Entity::cow(Vec3::new(1.5, -59., 9.5));
        dying.with_mob(|_, m| {
            m.health = 0.;
            m.dead = true;
            m.death_time = 19;
        });
        let dying = r.entities.spawn(dying);
        let mut tnt = Entity::primed_tnt(Vec3::new(11.5, -38.5, 13.5), 0.);
        tnt.delta = Vec3::default();
        let EntityKind::Tnt(data) = &mut tnt.kind else {
            unreachable!()
        };
        data.fuse = 1;
        let source = r.entities.spawn(tnt);
        let source_uuid = r.entities.get(source).unwrap().uuid;
        let original_slot = r.entities.row_of(original).unwrap();
        r.entities.track_score_removals(true);
        r.chunks.set_block(BlockPos::new(12, -39, 13), blocks::TNT);
        r.entities.hooks = hooks;

        assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
        let veto = mode == Mode::Veto;
        for id in [source, cube, dying] {
            assert!(r.entities.get(id).is_none());
        }
        for id in [original, husk] {
            assert_eq!(r.entities.get(id).is_some(), veto, "source {id}");
        }
        assert_eq!(r.entities.uid_by_uuid(&uuid), veto.then_some(original));
        let destroyed = r.entities.take_destroyed_holders();
        assert_eq!(destroyed.iter().filter(|&&id| id == source_uuid).count(), 1);
        if veto {
            assert_eq!(r.entities.row_of(original), Some(original_slot));
            assert!(!destroyed.contains(&uuid));
        }
        let parent = if veto { original } else { source + 1 };
        assert_eq!(r.entities.get(rider).unwrap().vehicle, Some(parent));
        assert!(r.entities.get(parent).unwrap().passengers.contains(&rider));
        if !veto {
            assert_eq!(
                r.entities
                    .get(source + 1)
                    .unwrap()
                    .kind
                    .mob()
                    .unwrap()
                    .mob_type,
                MobType::Frog
            );
            assert_eq!(
                r.entities
                    .get(source + 2)
                    .unwrap()
                    .kind
                    .mob()
                    .unwrap()
                    .mob_type,
                MobType::Zombie
            );
        }
        let chained = r
            .entities
            .iter()
            .find(|e| matches!(e.kind, EntityKind::Tnt(_)))
            .unwrap()
            .id;
        assert!((source + 5..=source + 7).contains(&chained));
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let calls = trace.lock().unwrap();
        let removed = |uid: i32| {
            calls
                .iter()
                .filter(|e| e.0 == abi::ENTITY_REMOVE && e.1 == uid as u64 + 1)
                .map(|e| e.2)
                .collect::<Vec<_>>()
        };
        assert_eq!(removed(source), [i32::from(abi::REMOVE_OTHER)]);
        for id in [cube, dying] {
            assert_eq!(removed(id), [i32::from(abi::REMOVE_DEATH)]);
        }
        for id in [original, husk] {
            if veto {
                assert!(removed(id).is_empty());
            } else {
                assert_eq!(removed(id), [i32::from(abi::REMOVE_CONVERSION)]);
            }
        }
        let admissions = calls
            .iter()
            .filter(|e| e.0 == abi::ENTITY_SPAWN)
            .map(|e| e.1 as i32 - 1)
            .collect::<Vec<_>>();
        assert_eq!(admissions, (source + 1..=chained).collect::<Vec<_>>());
        for id in source + 1..chained {
            assert_eq!(r.entities.get(id).is_none(), veto);
        }
        let index = |kind, uid: i32| {
            calls
                .iter()
                .position(|e| e.0 == kind && e.1 == uid as u64 + 1)
                .unwrap()
        };
        if !veto {
            assert!(index(abi::ENTITY_SPAWN, source + 1) < index(abi::ENTITY_REMOVE, original));
            assert!(index(abi::ENTITY_SPAWN, source + 2) < index(abi::ENTITY_REMOVE, husk));
        }
        assert!(index(abi::ENTITY_SPAWN, chained - 1) < index(abi::ENTITY_REMOVE, cube));
        assert!(index(abi::ENTITY_SPAWN, chained) < index(abi::ENTITY_REMOVE, source));
    }
}

mod harvest {
    use super::*;
    use mc_bamboo_blocks::entity::EntityKind;
    use mc_bamboo_core::BlockPos;
    use mc_bamboo_data::blocks;

    listener!(EXP_BOTTLE, FIREWORK_EXPLODE, SLIME_SPLIT);
    pub(super) fn inspect(_: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        match e.data {
            EventData::ExpBottle(x) => {
                assert!((3..=11).contains(&x.experience));
                (x.subject, x.experience, true)
            }
            EventData::FireworkExplode(x) => {
                assert_eq!(x.owner, 0);
                (x.subject, 0, true)
            }
            EventData::SlimeSplit(x) => {
                assert_eq!(x.size, 4);
                assert!((2..=4).contains(&x.count));
                (x.subject, x.count, true)
            }
            _ => unreachable!(),
        }
    }

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        run(h, workers, mode, trace, true);
    }

    pub(super) fn run(
        h: &mut Harness,
        workers: usize,
        mode: Mode,
        trace: &Mutex<Vec<Record>>,
        split: bool,
    ) {
        let r = h.region();
        let mut ids = Vec::new();
        for i in 0..32 {
            let y = -55 + 4 * (i / 8);
            let z = 1 + 2 * (i % 8);
            r.chunks
                .set_block(BlockPos::new(2, y - 1, z), blocks::STONE);
            let at = Vec3::new(2.5, f64::from(y), f64::from(z) + 0.5);
            for e in super::super::super::damage_bench::harvest(at) {
                ids.push(r.entities.spawn(e));
            }
        }
        assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
        for id in ids {
            assert!(r.entities.get(id).is_none(), "surviving source {id}");
        }
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let events = trace.lock().unwrap();
        let total = |kind| {
            events
                .iter()
                .filter(|e| e.0 == kind)
                .map(|e| e.2)
                .sum::<i32>()
        };
        for kind in [abi::EXP_BOTTLE, abi::FIREWORK_EXPLODE, abi::SLIME_SPLIT] {
            let expected = if kind != abi::SLIME_SPLIT || split {
                32
            } else {
                0
            };
            assert_eq!(events.iter().filter(|e| e.0 == kind).count(), expected);
        }
        let mut xp = 0;
        let mut children = 0;
        for e in r.entities.iter() {
            match &e.kind {
                EntityKind::ExperienceOrb(orb) => xp += orb.value * orb.count,
                _ => {
                    if let Some(m) = e.kind.mob() {
                        assert_eq!(m.cube.size, 2);
                        children += 1;
                    }
                }
            }
        }
        if !split {
            // 未登记分裂时子代照常生成。 / Children still spawn when splits are not observed.
            assert!((64..=128).contains(&children));
            assert_eq!(xp, total(abi::EXP_BOTTLE) * i32::from(mode != Mode::Veto));
        } else if mode == Mode::Veto {
            assert_eq!((xp, children), (0, 0));
        } else {
            assert_eq!(
                (xp, children),
                (total(abi::EXP_BOTTLE), total(abi::SLIME_SPLIT))
            );
        }
    }
}

// 只登记提交期事件时沿用普通计算器。 / Commit-only listeners keep the plain compute path.
mod harvest_commit {
    use super::{harvest::inspect, *};
    listener!(EXP_BOTTLE, FIREWORK_EXPLODE);

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        harvest::run(h, workers, mode, trace, false);
    }
}

mod breed {
    use super::*;
    listener!(ENTITY_BREED);

    pub(super) fn inspect(_: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        let EventData::EntityBreed(x) = e.data else {
            unreachable!()
        };
        assert_eq!((x.partner, x.player), (x.parent + 1, 0));
        (x.subject, x.parent as i32, true)
    }

    pub(super) fn pairs(r: &mut crate::region::Region) -> Vec<(i32, i32)> {
        (0..8)
            .map(|i| {
                let at = Vec3::new(4.5 + f64::from(i), -60., 12.5);
                let father = r.entities.spawn(Entity::cow(at));
                let mother = r.entities.spawn(Entity::cow(at.add(Vec3::new(0., 0., 1.))));
                r.entities.with_mut(father, |e: &mut Entity| {
                    e.kind.mob_mut().unwrap().pending_breed = Some(mother)
                });
                (father, mother)
            })
            .collect()
    }

    pub(super) fn check(
        r: &mut crate::region::Region,
        pairs: &[(i32, i32)],
        mode: Mode,
        trace: &Mutex<Vec<Record>>,
    ) {
        let calves = r
            .entities
            .iter()
            .filter(|e| e.kind.mob().is_some_and(|m| m.age < 0))
            .map(|e| e.id)
            .collect::<Vec<_>>();
        assert_eq!(calves.len(), if mode == Mode::Veto { 0 } else { 8 });
        for &(father, mother) in pairs {
            for parent in [father, mother] {
                let e = r.entities.get(parent).unwrap();
                let m = e.kind.mob().unwrap();
                assert!(m.in_love == 0 && m.age > 5990, "parent {parent}");
            }
        }
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let calls = trace.lock().unwrap();
        let births = calls
            .iter()
            .filter(|e| e.0 == abi::ENTITY_BREED)
            .map(|e| e.2 - 1)
            .collect::<Vec<_>>();
        assert_eq!(births, pairs.iter().map(|p| p.0).collect::<Vec<_>>());
        if mode == Mode::Check {
            let born = calls
                .iter()
                .filter(|e| e.0 == abi::ENTITY_BREED)
                .map(|e| e.1 as i32 - 1)
                .collect::<Vec<_>>();
            assert_eq!(born, calves);
        }
    }

    // 只登记繁殖时沿用普通计算器，在幼体入表处询问。
    // Breeding alone keeps the plain compute path and asks at admission.
    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        let r = h.region();
        let pairs = pairs(r);
        assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
        check(r, &pairs, mode, trace);
    }
}

mod pets {
    use super::*;
    use mc_bamboo_blocks::entity::mob::leash::{self, LeashDelayed};
    listener!(ENTITY_BREED, ENTITY_UNLEASH, ENTITY_TOGGLE_SWIM);

    fn inspect(api: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        match e.data {
            EventData::EntityUnleash(x) => {
                (x.subject, x.holder as i32 * 4 + i32::from(x.reason), false)
            }
            EventData::EntityToggleSwim(x) => {
                assert_eq!(x.enabled, 0);
                (x.subject, 0, true)
            }
            _ => breed::inspect(api, e),
        }
    }

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        let r = h.region();
        let mut expected = Vec::new();
        let mut tied = Vec::new();
        for i in 0..4 {
            let z = 1.5 + 3. * f64::from(i);
            let mut cow = |x| {
                r.entities
                    .spawn(Entity::by_mob_type(MobType::Cow, Vec3::new(x, -60., z)))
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
            expected.push((far, (holder + 1) * 4 + i32::from(abi::UNLEASH_DISTANCE)));
            expected.push((missing, 100000 * 4 + i32::from(abi::UNLEASH_INVALID)));
            tied.extend([(far, None), (near, Some(holder)), (missing, None)]);
        }
        let swimmers = (0..16)
            .map(|i| {
                let at = Vec3::new(4.5 + f64::from(i % 8), -60., 2.5 + 6. * f64::from(i / 8));
                let mut e = Entity::by_mob_type(MobType::Drowned, at);
                e.with_mob(|_, m| {
                    m.no_ai = true;
                    m.swimming = true;
                });
                r.entities.spawn(e)
            })
            .collect::<Vec<_>>();
        let pairs = breed::pairs(r);
        r.advance_tick();
        r.block_ticks.set_time(r.tick.game_time());
        assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
        for (uid, owner) in tied {
            let e = r.entities.get(uid).unwrap();
            assert_eq!(e.kind.mob().and_then(leash::leash_holder), owner, "{uid}");
        }
        for &uid in &swimmers {
            let e = r.entities.get(uid).unwrap();
            assert_eq!(e.kind.mob().unwrap().swimming, mode == Mode::Veto);
        }
        breed::check(r, &pairs, mode, trace);
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let calls = trace.lock().unwrap();
        let of = |kind| {
            calls
                .iter()
                .filter(|e| e.0 == kind)
                .map(|e| (e.1 as i32 - 1, e.2))
                .collect::<Vec<_>>()
        };
        assert_eq!(of(abi::ENTITY_UNLEASH), expected);
        assert_eq!(
            of(abi::ENTITY_TOGGLE_SWIM),
            swimmers.iter().map(|&uid| (uid, 0)).collect::<Vec<_>>()
        );
    }
}

mod taming {
    use super::*;
    listener!(ENTITY_TAME);

    fn inspect(_: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        let EventData::EntityTame(x) = e.data else {
            unreachable!()
        };
        assert_ne!((x.owner_uuid.high, x.owner_uuid.low), (0, 0));
        (x.subject, x.player as i32, true)
    }

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        let c = h.join_and_settle("Rider");
        let at = h.player(&c).position();
        let r = h.player_region(&c);
        if mode == Mode::Expired {
            let lease = Arc::new(mc_bamboo_plugin::Lease::default());
            lease.revoke();
            r.plugins.as_ref().unwrap().bridge.set_lease(lease);
        }
        // 先放一批不动的牛，让马落在靠后的批次。
        // Still cows go first so the horse lands in a later batch.
        for i in 0..40 {
            let mut cow =
                Entity::cow(at.add(Vec3::new(3. + f64::from(i % 8), 0., 3. + f64::from(i / 8))));
            cow.with_mob(|_, m| m.no_ai = true);
            r.entities.spawn(cow);
        }
        let mut horse = Entity::by_mob_type(MobType::Horse, at);
        horse.with_mob(|_, m| m.equine.as_mut().unwrap().temper = 100);
        let horse = r.entities.spawn(horse);
        assert!(crate::riding::reattach_passenger(r, c.id, horse));
        let mut ticks = 0;
        let tame = loop {
            r.advance_tick();
            r.block_ticks.set_time(r.tick.game_time());
            assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
            let e = r.entities.get(horse).unwrap();
            let tame = e.kind.mob().unwrap().equine.as_ref().unwrap().tame;
            if tame || e.passengers.is_empty() {
                break tame;
            }
            ticks += 1;
            assert!(ticks < 4000, "the taming roll never came up");
        };
        assert_eq!(tame, mode != Mode::Veto);
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let rider = crate::plugin::handle(c.id) as i32;
        assert_eq!(
            *trace.lock().unwrap(),
            [Record(abi::ENTITY_TAME, horse as u64 + 1, rider, false)]
        );
    }
}

mod trade {
    use super::{super::super::damage_bench as bench, *};
    use mc_bamboo_blocks::entity::EntityKind;
    use mc_bamboo_core::BlockPos;

    listener!(
        PIGLIN_BARTER,
        VILLAGER_CAREER_CHANGE,
        VILLAGER_ACQUIRE_TRADE,
        VILLAGER_REPLENISH_TRADE
    );

    pub(super) fn inspect(_: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        match e.data {
            EventData::PiglinBarter(x) => (x.subject, x.stacks, true),
            EventData::VillagerCareerChange(x) => (x.subject, x.previous * 100 + x.proposed, true),
            EventData::VillagerAcquireTrade(x) => {
                assert!(x.uses == 0 && x.max_uses > 0 && x.count > 0);
                (x.subject, x.result, true)
            }
            EventData::VillagerReplenishTrade(x) => {
                assert_eq!(
                    (x.cost, x.result, x.count, x.max_uses),
                    (items::EMERALD, items::APPLE, 1, 12)
                );
                (x.subject, x.uses, true)
            }
            _ => unreachable!(),
        }
    }

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        run(h, workers, mode, trace, true);
    }

    pub(super) fn run(
        h: &mut Harness,
        workers: usize,
        mode: Mode,
        trace: &Mutex<Vec<Record>>,
        compute: bool,
    ) {
        bench::work_hours(h);
        let r = h.region();
        r.start_clock(crate::global::GameTime(1000));
        let librarian = mc_bamboo_data::villager::profession_id("minecraft:librarian").unwrap();
        let none = mc_bamboo_data::villager::profession_id("minecraft:none").unwrap();
        let barterers = (0..8)
            .map(|i| {
                r.entities
                    .spawn(bench::barterer(Vec3::new(1.5 + f64::from(i), -60., 1.5)))
            })
            .collect::<Vec<_>>();
        let apprentices = (0..8)
            .map(|i| {
                r.entities
                    .spawn(bench::apprentice(Vec3::new(1.5 + f64::from(i), -60., 3.5)))
            })
            .collect::<Vec<_>>();
        let cell = |i: i32| BlockPos::new(2 + 3 * (i % 4), -60, 7 + 4 * (i / 4));
        let mut clerk = |i, offers| {
            bench::stall(r, cell(i));
            r.entities.spawn(bench::clerk(cell(i), offers))
        };
        let stocked = (0..4)
            .map(|i| clerk(i, Some(vec![bench::offer(3), bench::offer(0)])))
            .collect::<Vec<_>>();
        let fresh = (4..8).map(|i| clerk(i, None)).collect::<Vec<_>>();
        let veto = mode == Mode::Veto;
        let tick = |r: &mut crate::region::Region| {
            r.advance_tick();
            r.block_ticks.set_time(r.tick.game_time());
            assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
        };
        tick(r);
        for &uid in &barterers {
            let e = r.entities.get(uid).unwrap();
            assert!(
                e.kind
                    .mob()
                    .unwrap()
                    .equipment
                    .get(EquipmentSlot::OffHand)
                    .is_empty()
            );
        }
        let thrown = r
            .entities
            .iter()
            .filter(|e| matches!(e.kind, EntityKind::Item(_)))
            .count();
        for &uid in &apprentices {
            let e = r.entities.get(uid).unwrap();
            let kept = veto && compute;
            assert_eq!(
                e.kind.mob().unwrap().villager.profession,
                if kept { librarian } else { none },
                "{uid}"
            );
        }
        let of = |kind| {
            trace
                .lock()
                .unwrap()
                .iter()
                .filter(|e| e.0 == kind)
                .map(|e| (e.1 as i32 - 1, e.2))
                .collect::<Vec<_>>()
        };
        if matches!(mode, Mode::Check | Mode::Veto) {
            let bartered = of(abi::PIGLIN_BARTER);
            assert_eq!(bartered.iter().map(|e| e.0).collect::<Vec<_>>(), barterers);
            let stacks = bartered.iter().map(|e| e.1).sum::<i32>();
            assert!(stacks >= 8);
            assert_eq!(thrown as i32, if veto { 0 } else { stacks });
            let expected = if compute {
                apprentices
                    .iter()
                    .map(|&uid| (uid, librarian * 100 + none))
                    .collect()
            } else {
                Vec::new()
            };
            assert_eq!(of(abi::VILLAGER_CAREER_CHANGE), expected);
        } else {
            assert!(thrown >= 8);
        }
        let mut ticks = 0;
        loop {
            let done = stocked.iter().chain(&fresh).all(|&uid| {
                let e = r.entities.get(uid).unwrap();
                let v = &e.kind.mob().unwrap().villager;
                v.offers.is_some() && (v.restocks_today == 1 || fresh.contains(&uid))
            });
            if done {
                break;
            }
            ticks += 1;
            assert!(ticks < 400, "the workstation roll never came up");
            tick(r);
        }
        for &uid in &stocked {
            let e = r.entities.get(uid).unwrap();
            let v = &e.kind.mob().unwrap().villager;
            assert_eq!(v.profession, librarian);
            let offers = v.offers.as_ref().unwrap();
            let kept = veto && compute;
            assert_eq!(
                (offers[0].uses, offers[1].uses),
                (if kept { 3 } else { 0 }, 0)
            );
            assert_eq!((offers[0].demand, offers[1].demand), (-6, -12));
        }
        let acquired = of(abi::VILLAGER_ACQUIRE_TRADE);
        let replenished = of(abi::VILLAGER_REPLENISH_TRADE);
        for &uid in &fresh {
            let e = r.entities.get(uid).unwrap();
            let offers = e.kind.mob().unwrap().villager.offers.as_ref().unwrap();
            if !matches!(mode, Mode::Check | Mode::Veto) {
                assert!(!offers.is_empty());
                continue;
            }
            let asked = acquired.iter().filter(|e| e.0 == uid).count();
            assert!(asked > 0, "{uid}");
            assert_eq!(offers.len(), if veto { 0 } else { asked });
        }
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        assert_eq!(acquired.iter().filter(|e| !fresh.contains(&e.0)).count(), 0);
        let mut expected = if compute {
            stocked.iter().map(|&uid| (uid, 3)).collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        let mut seen = replenished;
        seen.sort_unstable();
        expected.sort_unstable();
        assert_eq!(seen, expected);
    }
}

// 没有监听时，并行驱动也要把提交期生成的交易表写回发出命令的村民。
// Without listeners the parallel driver still stores offers generated at commit on the emitter.
#[test]
fn parallel_clerks_keep_offers_generated_at_commit() {
    use super::super::damage_bench as bench;
    let mut h = Harness::new_with_island_threads(2, false, 0);
    h.ensure_loaded(&[ChunkPos::new(0, 0)]);
    bench::work_hours(&mut h);
    let r = h.region();
    r.start_clock(crate::global::GameTime(1000));
    r.entities.set_entity_seeds(1234);
    let cell = mc_bamboo_core::BlockPos::new(4, -60, 4);
    bench::stall(r, cell);
    let clerk = r.entities.spawn(bench::clerk(cell, None));
    let precise_noop = std::env::var("BAMBOO_TEST_PLUGIN").as_deref() == Ok("noop-precise");
    let mut ticks = 0;
    let stored = loop {
        r.advance_tick();
        r.block_ticks.set_time(r.tick.game_time());
        assert_eq!(run_entity_ticks_with_mode(4, r, None).1, precise_noop);
        let e = r.entities.get(clerk).unwrap();
        if let Some(offers) = &e.kind.mob().unwrap().villager.offers {
            break offers.len();
        }
        ticks += 1;
        assert!(ticks < 400, "the workstation roll never came up");
    };
    assert!(stored > 0);
    h.shut_down();
}

// 只登记提交期事件时沿用普通计算器。 / Commit-only listeners keep the plain compute path.
mod trade_commit {
    use super::{trade::inspect, *};
    listener!(PIGLIN_BARTER, VILLAGER_ACQUIRE_TRADE);

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        trade::run(h, workers, mode, trace, false);
    }
}

mod litter {
    use super::{super::super::damage_bench as bench, *};

    listener!(ENTITY_PICKUP_ITEM, ITEM_DESPAWN, ITEM_MERGE);

    pub(super) fn inspect(_: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        match e.data {
            EventData::EntityPickupItem(x) => {
                assert!(matches!(
                    x.item_id,
                    items::IRON_SWORD | items::DIRT | items::WHEAT
                ));
                (x.subject, (x.item as i32 - 1) % 1000 * 100 + x.count, true)
            }
            EventData::ItemDespawn(x) => {
                assert_eq!((x.item_id, x.count), (items::STONE, 64));
                (x.subject, x.count, true)
            }
            EventData::ItemMerge(x) => {
                assert_eq!(x.item_id, items::DIRT);
                let target = (x.target as i32 - 1) % 1000;
                (
                    x.subject,
                    target * 10000 + x.count * 100 + x.target_count,
                    true,
                )
            }
            _ => unreachable!(),
        }
    }

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        compare(h, workers, mode, trace, true);
    }

    // 只监听不取消时，期末实体和随机种子要和无插件一致。
    // A passive listener must leave the same entities and seeds as no plugin.
    pub(super) fn compare(
        h: &mut Harness,
        workers: usize,
        mode: Mode,
        trace: &Mutex<Vec<Record>>,
        compute: bool,
    ) {
        run(h, workers, mode, trace, compute);
        if workers != 4 || mode != Mode::Check {
            return;
        }
        let mut plain = Harness::new_with_island_threads(2, false, 0);
        plain.ensure_loaded(&[ChunkPos::new(0, 0)]);
        if let Some(session) = plain.world.plugins.take() {
            session.hooks.disable();
        }
        let r = plain.region();
        r.hook_mask = 0;
        r.extended_hooks = Default::default();
        r.plugins = None;
        r.entities.hooks = Default::default();
        r.entities.set_entity_seeds(1234);
        run(
            &mut plain,
            workers,
            Mode::Disable,
            &Mutex::new(Vec::new()),
            compute,
        );
        let state = |h: &mut Harness| {
            let r = h.region();
            (
                r.entities.iter().collect::<Vec<_>>(),
                r.random.source().seed(),
                r.entities.next_entity_seed(),
            )
        };
        assert_eq!(state(h), state(&mut plain));
        plain.shut_down();
    }

    fn run(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>, compute: bool) {
        let r = h.region();
        let at = |x: f64, z: f64| Vec3::new(x, -60., z);
        let expiring = (0..24)
            .map(|i| {
                let spot = at(1.5 + f64::from(i % 12), 0.5 + f64::from(i / 12));
                r.entities
                    .spawn(bench::litter(spot, items::STONE, 64, 5999, 1))
            })
            .collect::<Vec<_>>();
        // 同一格的三堆，按编号顺序落地时逐级并入。
        // Three stacks on one spot fold into each other as their commands land in UID order.
        let piles = (0..6)
            .map(|i| {
                let spot = at(1.5 + 2. * f64::from(i), 4.5);
                [10, 20, 30].map(|n| {
                    r.entities
                        .spawn(bench::litter(spot, items::DIRT, n, 100, 39))
                })
            })
            .collect::<Vec<_>>();
        let takers = (0..4)
            .map(|i| {
                let spot = at(1.5 + 3. * f64::from(i), 8.5);
                let sword = r
                    .entities
                    .spawn(bench::litter(spot, items::IRON_SWORD, 1, 0, 1));
                (r.entities.spawn(bench::scavenger(spot, None)), sword)
            })
            .collect::<Vec<_>>();
        // 两只僵尸够得着同一把剑。 / Two zombies reach the same sword.
        let rivals = (0..2)
            .map(|i| {
                let x = 2.5 + 6. * f64::from(i);
                let sword =
                    r.entities
                        .spawn(bench::litter(at(x, 11.5), items::IRON_SWORD, 1, 0, 1));
                let first = r.entities.spawn(bench::scavenger(at(x - 0.5, 11.5), None));
                let second = r.entities.spawn(bench::scavenger(at(x + 0.5, 11.5), None));
                (first, second, sword)
            })
            .collect::<Vec<_>>();
        // 同一刻既要合并又被捡的一对，僵尸编号在后和在前各一组。
        // A pair that merges and is picked up in one tick, with the zombie after and before the stacks.
        let mut contested = |zombie_first: bool, x: f64| {
            let spot = at(x, 14.5);
            let early = zombie_first.then(|| r.entities.spawn(bench::scavenger(spot, None)));
            let small = r
                .entities
                .spawn(bench::litter(spot, items::DIRT, 3, 100, 39));
            let large = r
                .entities
                .spawn(bench::litter(spot, items::DIRT, 5, 100, 39));
            let zombie = early.unwrap_or_else(|| r.entities.spawn(bench::scavenger(spot, None)));
            (zombie, small, large)
        };
        let late = contested(false, 2.5);
        let early = contested(true, 8.5);
        // 两名村民看中同一堆 10 个小麦，编号在前的只装得下 4 个。
        // Two villagers want one stack of ten wheat; the lower UID only has room for four.
        let (wheat, cramped, roomy) = {
            let spot = at(14.5, 14.5);
            let wheat = r
                .entities
                .spawn(bench::litter(spot, items::WHEAT, 10, 0, 1));
            let [cramped, roomy] = [-0.5, 0.5].map(|dx| {
                let mut e = Entity::by_mob_type(MobType::Villager, spot.add(Vec3::new(dx, 0., 0.)));
                e.with_mob(|_, m| {
                    m.no_ai = true;
                    m.persistence_required = true;
                    m.can_pick_up_loot = true;
                    if dx < 0. {
                        for _ in 0..7 {
                            m.villager
                                .inventory
                                .add_item(ItemStack::new(items::DIRT, 64));
                        }
                        m.villager
                            .inventory
                            .add_item(ItemStack::new(items::WHEAT, 60));
                    }
                });
                r.entities.spawn(e)
            });
            (wheat, cramped, roomy)
        };
        r.advance_tick();
        r.block_ticks.set_time(r.tick.game_time());
        assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);

        let veto = mode == Mode::Veto;
        let kept = veto && compute;
        let ground = |uid: i32| {
            r.entities
                .get(uid)
                .map(|e| e.ground().map_or((0, 0), |g| (g.stack.count, g.age)))
        };
        let held = |uid: i32| {
            let e = r.entities.get(uid).unwrap();
            let stack = e.kind.mob().unwrap().equipment.get(EquipmentSlot::MainHand);
            (stack.item, stack.count)
        };
        let empty = (ItemStack::empty().item, 0);
        for &uid in &expiring {
            assert_eq!(ground(uid), kept.then_some((64, 0)), "expiring {uid}");
        }
        for pile in &piles {
            let counts = pile.map(|uid| ground(uid).map(|g| g.0));
            if veto {
                assert_eq!(counts, [Some(10), Some(20), Some(30)]);
            } else {
                assert_eq!(counts, [None, None, Some(60)]);
            }
        }
        for &(zombie, sword) in &takers {
            assert_eq!(ground(sword).is_some(), kept, "sword {sword}");
            assert_eq!(held(zombie) == empty, kept, "taker {zombie}");
        }
        for &(first, second, sword) in &rivals {
            assert_eq!(ground(sword).is_some(), kept);
            assert_eq!(held(first) == empty, kept, "first rival {first}");
            assert_eq!(held(second), empty, "second rival {second}");
        }
        // 落地按地上剩余结算：后一名只拿到前一名剩下的 6 个。
        // Commits settle against what is left: the later villager only gets the remaining six.
        let wheat_of = |uid: i32| {
            r.entities
                .get(uid)
                .unwrap()
                .kind
                .mob()
                .unwrap()
                .villager
                .inventory
                .count_item(items::WHEAT)
        };
        assert_eq!(
            (wheat_of(cramped), wheat_of(roomy), ground(wheat)),
            if kept {
                (60, 0, Some((10, 1)))
            } else {
                (64, 6, None)
            }
        );
        for &(zombie, small, large) in [&late, &early] {
            let total = [small, large]
                .iter()
                .filter_map(|&uid| ground(uid))
                .map(|g| g.0)
                .sum::<i32>()
                + held(zombie).1;
            assert_eq!(total, 8, "stacks near {zombie}");
        }
        if workers > 0 {
            let state = |(zombie, small, large): (i32, i32, i32)| {
                (
                    held(zombie).1,
                    ground(small).map(|g| g.0),
                    ground(large).map(|g| g.0),
                )
            };
            // 僵尸在后：先合并，捡的那一堆已经不在，手里退空。
            // Zombie last: the merge lands first, the picked stack is gone and the hand is emptied.
            assert_eq!(
                state(late),
                if kept {
                    (0, Some(3), Some(5))
                } else if veto {
                    (3, None, Some(5))
                } else {
                    (0, None, Some(8))
                }
            );
            // 僵尸在前：先捡走小堆，合并找不到它。
            // Zombie first: the small stack is taken before its merge lands.
            assert_eq!(
                state(early),
                if kept {
                    (0, Some(3), Some(5))
                } else {
                    (3, None, Some(5))
                }
            );
        }
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let calls = trace.lock().unwrap();
        let of = |kind| {
            calls
                .iter()
                .filter(|e| e.0 == kind)
                .map(|e| (e.1 as i32 - 1, e.2))
                .collect::<Vec<_>>()
        };
        let code = |uid: i32| uid % 1000;
        let merges = of(abi::ITEM_MERGE);
        let mut expected = Vec::new();
        for &[a, b, c] in &piles {
            if veto {
                // 每条命令各问一遍，数量始终是落地时的实际值。
                // Every command asks again, always with the counts at commit.
                for (from, to, n, m) in [
                    (a, b, 10, 20),
                    (a, c, 10, 30),
                    (a, b, 10, 20),
                    (b, c, 20, 30),
                    (a, c, 10, 30),
                    (b, c, 20, 30),
                ] {
                    expected.push((from, code(to) * 10000 + n * 100 + m));
                }
            } else {
                expected.push((a, code(b) * 10000 + 1020));
                // 第二次合并时来源已经是并入后的 30。 / The second merge reports the folded 30.
                expected.push((b, code(c) * 10000 + 3030));
            }
        }
        if workers > 0 {
            let (_, small, large) = late;
            // 被拒绝时两堆各自的命令都会再问一遍。 / A refusal is asked again by the other stack's command.
            let asks = if veto { 2 } else { 1 };
            expected.extend(vec![(small, code(large) * 10000 + 305); asks]);
            if kept {
                let (_, small, large) = early;
                expected.extend([(small, code(large) * 10000 + 305); 2]);
            }
            assert_eq!(merges, expected);
        } else {
            assert_eq!(merges[..expected.len()], expected);
        }
        if !compute {
            assert_eq!(calls.len(), merges.len());
            return;
        }
        assert_eq!(
            of(abi::ITEM_DESPAWN),
            expiring.iter().map(|&uid| (uid, 64)).collect::<Vec<_>>()
        );
        let pickups = of(abi::ENTITY_PICKUP_ITEM);
        let asked = |zombie: i32| {
            pickups
                .iter()
                .filter(|e| e.0 == zombie)
                .map(|e| e.1)
                .collect::<Vec<_>>()
        };
        for &(zombie, sword) in &takers {
            assert_eq!(asked(zombie), [code(sword) * 100 + 1]);
        }
        for &(first, second, sword) in &rivals {
            assert_eq!(asked(first), [code(sword) * 100 + 1]);
            // 并行驱动里两只都按刻初快照问，精确驱动里后一只已经看不到剑。
            // Both ask from the tick-start snapshot in parallel. The precise driver hides the sword from the second.
            let seen = workers > 0 || veto;
            assert_eq!(asked(second).len(), usize::from(seen));
        }
        // 并行驱动里后一名仍按刻初的 10 个问。 / In parallel the later villager still asks for the initial ten.
        assert_eq!(asked(cramped), [code(wheat) * 100 + 10]);
        assert_eq!(
            asked(roomy),
            [code(wheat) * 100 + if workers > 0 || veto { 10 } else { 6 }]
        );
        if workers > 0 {
            for (zombie, small, large) in [late, early] {
                assert_eq!(
                    asked(zombie),
                    [code(small) * 100 + 3, code(large) * 100 + 5]
                );
            }
        }
    }
}

// 只登记合并时沿用普通计算器，在命令落地处询问。
// Merging alone keeps the plain compute path and asks where commands land.
mod litter_commit {
    use super::{litter::inspect, *};
    listener!(ITEM_MERGE);

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        litter::compare(h, workers, mode, trace, false);
    }
}

mod brew {
    use super::{super::super::damage_bench as bench, *};
    use mc_bamboo_blocks::entity::{EntityKind, area_effect_cloud};
    use mc_bamboo_core::{BlockPos, Hand};
    use mc_bamboo_data::{
        blocks,
        registries::{mob_effect, potion},
    };

    listener!(
        PLAYER_FISH,
        POTION_SPLASH,
        LINGERING_POTION_SPLASH,
        AREA_EFFECT_CLOUD_APPLY
    );

    pub(super) fn inspect(api: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        match e.data {
            EventData::PlayerFish(x) => {
                assert_eq!(x.caught, 0);
                // 浮漂刻里的主体是浮漂。 / The bobber is the subject during its tick.
                let s = api.entity_subject(x.hook).unwrap();
                let value = i32::from(x.state) * 10 + i32::from(x.hand);
                (s, value, x.state != abi::FISH_FAILED_ATTEMPT)
            }
            EventData::PotionSplash(x) => (x.subject, x.potion, true),
            EventData::LingeringPotionSplash(x) => (x.subject, 100 + x.potion, true),
            EventData::AreaEffectCloudApply(x) => {
                assert!(x.radius > 0.);
                (x.subject, x.target as i32 - 1, true)
            }
            _ => unreachable!(),
        }
    }

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        compare(h, workers, mode, trace, true);
    }

    // 只监听不取消时，期末实体和随机种子要和无插件一致。
    // A passive listener must leave the same entities and seeds as no plugin.
    pub(super) fn compare(
        h: &mut Harness,
        workers: usize,
        mode: Mode,
        trace: &Mutex<Vec<Record>>,
        fish: bool,
    ) {
        run(h, workers, mode, trace, fish);
        if workers != 4 || mode != Mode::Check {
            return;
        }
        let mut plain = Harness::new_with_island_threads(2, false, 0);
        plain.ensure_loaded(&[ChunkPos::new(0, 0)]);
        if let Some(session) = plain.world.plugins.take() {
            session.hooks.disable();
        }
        let r = plain.region();
        r.hook_mask = 0;
        r.extended_hooks = Default::default();
        r.plugins = None;
        r.entities.hooks = Default::default();
        r.entities.set_entity_seeds(1234);
        run(
            &mut plain,
            workers,
            Mode::Disable,
            &Mutex::new(Vec::new()),
            fish,
        );
        let state = |h: &mut Harness| {
            let r = h.region();
            (
                r.entities.iter().collect::<Vec<_>>(),
                r.random.source().seed(),
                r.entities.next_entity_seed(),
            )
        };
        assert_eq!(state(h), state(&mut plain));
        plain.shut_down();
    }

    fn run(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>, fish: bool) {
        let c = h.join_and_settle("Angler");
        let at = h.player(&c).position();
        let r = h.player_region(&c);
        if mode == Mode::Expired {
            let lease = Arc::new(mc_bamboo_plugin::Lease::default());
            lease.revoke();
            r.plugins.as_ref().unwrap().bridge.set_lease(lease);
        }
        let owner = {
            let player = r.players.get_mut(&c.id).unwrap();
            let slot = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[slot] = ItemStack::new(items::FISHING_ROD, 1);
            (player.id.0, *player.uuid.as_bytes())
        };
        // 计时错开的浮漂：快要上钩、快要咬钩、正在试探。
        // Staggered bobbers: about to be lured, about to bite, nibbling.
        let ground = BlockPos::containing(at).below();
        let bobbers = (0..12)
            .map(|i| {
                let water = ground.offset(-8 + i % 6, 0, 3 + i / 6);
                r.chunks.set_block(water, blocks::WATER);
                let n = 1 + i;
                let (lured, hooked, nibble) = match i % 3 {
                    0 => (n, 0, 0),
                    1 => (0, n, 0),
                    _ => (0, 0, n),
                };
                r.entities
                    .spawn(bench::bobber(owner, water, lured, hooked, nibble))
            })
            .collect::<Vec<_>>();
        let mut herd = |x: f64, z: f64| {
            [(-1., -1.), (1., -1.), (-1., 1.), (1., 1.)].map(|(dx, dz)| {
                let mut cow = Entity::cow(at.add(Vec3::new(x + dx, 0., z + dz)));
                cow.with_mob(|_, m| m.no_ai = true);
                r.entities.spawn(cow)
            })
        };
        let splashed = herd(7., 0.);
        let lingered = herd(7., 10.);
        let soaked = herd(-7., -8.);
        // 不缩小、不到期的再生药云。 / A regeneration cloud that neither shrinks nor expires.
        let regeneration = bench::potion(items::LINGERING_POTION, potion::REGENERATION);
        let mut cloud = area_effect_cloud::lingering(&regeneration, None, None);
        cloud.radius_on_use = 0.;
        cloud.radius_per_tick = 0.;
        cloud.duration = -1;
        cloud.wait_time = 0;
        let cloud = r.entities.spawn(area_effect_cloud::entity(
            at.add(Vec3::new(-7., 0., -8.)),
            cloud,
        ));
        let splash = r.entities.spawn(bench::thrown(
            at.add(Vec3::new(7., 0.25, 0.)),
            bench::potion(items::SPLASH_POTION, potion::SWIFTNESS),
        ));
        let lingering = r.entities.spawn(bench::thrown(
            at.add(Vec3::new(7., 0.25, 10.)),
            bench::potion(items::LINGERING_POTION, potion::SLOWNESS),
        ));
        for _ in 0..60 {
            r.advance_tick();
            r.block_ticks.set_time(r.tick.game_time());
            assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
        }
        // 拒绝喷溅和破碎时不挂效果、不留药云；拒绝施加时不记受害者。
        // A refused splash leaves no effects or cloud; a refused application records no victim.
        let kept = mode == Mode::Veto;
        let affected = |uid: i32, effect: i32| {
            r.entities
                .get(uid)
                .unwrap()
                .kind
                .mob()
                .unwrap()
                .effects
                .amplifier(effect)
                .is_some()
        };
        for (herd, effect) in [
            (splashed, mob_effect::SPEED),
            (lingered, mob_effect::SLOWNESS),
            (soaked, mob_effect::REGENERATION),
        ] {
            for cow in herd {
                assert_eq!(affected(cow, effect), !kept, "cow {cow}");
            }
        }
        let clouds = r
            .entities
            .iter()
            .filter(|e| matches!(&e.kind, EntityKind::AreaEffectCloud(c) if c.potion == Some(potion::SLOWNESS)))
            .count();
        assert_eq!(clouds, usize::from(!kept));
        assert!(r.entities.get(splash).is_none() && r.entities.get(lingering).is_none());
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let calls = trace.lock().unwrap();
        let of = |kind| {
            calls
                .iter()
                .filter(|e| e.0 == kind)
                .map(|e| (e.1 as i32 - 1, e.2))
                .collect::<Vec<_>>()
        };
        assert_eq!(of(abi::POTION_SPLASH), [(splash, potion::SWIFTNESS)]);
        assert_eq!(
            of(abi::LINGERING_POTION_SPLASH),
            [(lingering, 100 + potion::SLOWNESS)]
        );
        let applied = of(abi::AREA_EFFECT_CLOUD_APPLY);
        // 每 5 刻逐个询问；接受后 20 刻内不再问同一头牛。
        // Each target is asked every fifth tick; an accepted one rests for 20 ticks.
        let regen = applied.iter().filter(|a| a.0 == cloud).count();
        assert_eq!(regen, if kept { 48 } else { 12 });
        assert_eq!(applied.len() == regen, kept);
        if !fish {
            assert!(of(abi::PLAYER_FISH).is_empty());
            return;
        }
        let states = |uid: i32| {
            of(abi::PLAYER_FISH)
                .into_iter()
                .filter(|a| a.0 == uid)
                .map(|a| a.1 / 10)
                .collect::<Vec<_>>()
        };
        let [lured, bite, failed] =
            [abi::FISH_LURED, abi::FISH_BITE, abi::FISH_FAILED_ATTEMPT].map(i32::from);
        for (i, &bobber) in bobbers.iter().enumerate() {
            let seen = states(bobber);
            match i % 3 {
                0 if kept => assert_eq!(seen, [lured]),
                0 => assert!(seen[0] == lured && seen.len() <= 3, "{seen:?}"),
                1 if kept => assert_eq!(seen, [bite]),
                1 => assert_eq!(seen, [bite, failed]),
                _ => assert_eq!(seen, [failed]),
            }
        }
    }
}

mod brew_commit {
    use super::{brew::inspect, *};
    listener!(
        POTION_SPLASH,
        LINGERING_POTION_SPLASH,
        AREA_EFFECT_CLOUD_APPLY
    );

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        brew::compare(h, workers, mode, trace, false);
    }
}

mod roam {
    use super::{super::super::damage_bench as bench, *};
    listener!(TARGET_CHANGE, ENTITY_TELEPORT);

    pub(super) fn inspect(_: Api, e: &Event<'_>) -> (abi::EntitySubject, i32, bool) {
        match e.data {
            EventData::TargetChange(x) => {
                assert_eq!(x.player, 0);
                (x.subject, x.proposed as i32 - 1, true)
            }
            EventData::EntityTeleport(x) => {
                let cell = |v: f64| v.floor() as i32;
                (x.subject, cell(x.to.x) * 1000 + cell(x.to.z), true)
            }
            _ => unreachable!(),
        }
    }

    fn scene(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        run(h, workers, mode, trace);
        if workers != 4 || mode != Mode::Check {
            return;
        }
        // 只监听不取消时，期末实体和随机种子要和无插件一致。
        // A passive listener must leave the same entities and seeds as no plugin.
        let mut plain = Harness::new_with_island_threads(2, false, 0);
        plain.ensure_loaded(&[ChunkPos::new(0, 0)]);
        if let Some(session) = plain.world.plugins.take() {
            session.hooks.disable();
        }
        let r = plain.region();
        r.hook_mask = 0;
        r.extended_hooks = Default::default();
        r.plugins = None;
        r.entities.hooks = Default::default();
        r.entities.set_entity_seeds(1234);
        run(&mut plain, workers, Mode::Disable, &Mutex::new(Vec::new()));
        let state = |h: &mut Harness| {
            let r = h.region();
            (
                r.entities.iter().collect::<Vec<_>>(),
                r.random.source().seed(),
                r.entities.next_entity_seed(),
            )
        };
        assert_eq!(state(h), state(&mut plain));
        plain.shut_down();
    }

    fn run(h: &mut Harness, workers: usize, mode: Mode, trace: &Mutex<Vec<Record>>) {
        let c = h.join_and_settle("Roamer");
        let at = h.player(&c).position();
        let r = h.player_region(&c);
        if mode == Mode::Expired {
            let lease = Arc::new(mc_bamboo_plugin::Lease::default());
            lease.revoke();
            r.plugins.as_ref().unwrap().bridge.set_lease(lease);
        }
        let owner = *r.players[&c.id].uuid.as_bytes();
        // 四对相隔 4 格的僵尸和不动的村民。 / Four zombies four blocks from still villagers.
        let pairs = (0..4)
            .map(|i| {
                let x = -6. + 4. * f64::from(i);
                let mut villager =
                    Entity::by_mob_type(MobType::Villager, at.add(Vec3::new(x, 0., 8.)));
                villager.with_mob(|_, m| {
                    m.no_ai = true;
                    m.persistence_required = true;
                });
                let villager = r.entities.spawn(villager);
                let mut zombie =
                    Entity::by_mob_type(MobType::Zombie, at.add(Vec3::new(x, 0., 12.)));
                zombie.with_mob(|_, m| m.persistence_required = true);
                (r.entities.spawn(zombie), villager)
            })
            .collect::<Vec<_>>();
        // 离主人 14 格以外的狼。 / Tamed wolves more than 14 blocks from their owner.
        let wolves = (0..3)
            .map(|i| {
                r.entities.spawn(bench::stray(
                    owner,
                    at.add(Vec3::new(14. + 2. * f64::from(i), 0., -2.)),
                ))
            })
            .collect::<Vec<_>>();
        const TICKS: usize = 40;
        for _ in 0..TICKS {
            r.advance_tick();
            r.block_ticks.set_time(r.tick.game_time());
            assert_eq!(run_entity_ticks_with_mode(workers, r, None).1, workers == 0);
        }
        let kept = mode == Mode::Veto;
        let get = |uid: i32| r.entities.get(uid).unwrap();
        let targets = pairs
            .iter()
            .filter(|&&(zombie, _)| get(zombie).kind.mob().unwrap().target.is_some())
            .count();
        if kept {
            assert_eq!(targets, 0);
        } else {
            assert!(targets > 0);
        }
        for &wolf in &wolves {
            let near = get(wolf).position.distance_to_sqr(at) < 36.;
            assert_eq!(near, !kept, "wolf {wolf}");
        }
        if !matches!(mode, Mode::Check | Mode::Veto) {
            return;
        }
        let calls = trace.lock().unwrap();
        let of = |kind, uid: i32| {
            calls
                .iter()
                .filter(|e| e.0 == kind && e.1 as i32 - 1 == uid)
                .map(|e| e.2)
                .collect::<Vec<_>>()
        };
        // 拒绝的落点换下一格再问。 / A refused landing moves on to the next cell.
        for &wolf in &wolves {
            let asked = of(abi::ENTITY_TELEPORT, wolf).len();
            assert!(
                if kept { asked > 1 } else { asked == 1 },
                "wolf {wolf} {asked}"
            );
        }
        // 被拒绝的僵尸继续按原间隔挑村民。 / A refused zombie keeps picking villagers at the usual interval.
        let villagers = pairs.iter().map(|p| p.1).collect::<Vec<_>>();
        for &(zombie, _) in &pairs {
            let asked = of(abi::TARGET_CHANGE, zombie);
            assert!(asked.iter().all(|t| villagers.contains(t)), "{asked:?}");
            assert_eq!(asked.len() > 1, kept && !asked.is_empty(), "{asked:?}");
        }
    }
}
