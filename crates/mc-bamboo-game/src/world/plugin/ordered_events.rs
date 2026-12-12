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
            mc_bamboo_data::damage_type_id(DamageKind::Thorns.name()).unwrap()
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
