//! 验证算阶段和提交期使用同一种实体权限。 / The same entity access during compute and commit.
use crate::{interaction::run_entity_ticks_with_mode, world::tests::Harness};
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, ScoreboardEdit, Status, abi};
use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_core::{ChunkPos, Vec3};
use mc_bamboo_data::items;
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Check,
    Veto,
    Edit,
    Disable,
    Expired,
    Revoke,
    Fail,
}
static MODE: Mutex<Mode> = Mutex::new(Mode::Check);
static LEASE: Mutex<Option<Arc<mc_bamboo_plugin::Lease>>> = Mutex::new(None);
static CALLS: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
struct Access(Api);

impl Access {
    fn check(&self, s: abi::EntitySubject) -> Result<(), Status> {
        let a = self.0;
        let id = s.entity;
        assert_eq!(a.entity_subject(id)?.entity, id);
        assert_eq!(a.entity_by_id((id - 1) as i32)?, id);
        assert_eq!(a.entity_by_uuid(s.uuid)?, id);
        assert_eq!(a.entity_subject(id + 1).err(), Some(Status::UNAVAILABLE));
        assert_eq!(
            a.entity_by_uuid(abi::Uuid { high: 0, low: 0 }),
            Err(Status::UNAVAILABLE)
        );
        for other in [id, id + 1] {
            assert_eq!(a.entity_health(other), Err(Status::UNAVAILABLE));
            assert_eq!(a.set_entity_health(other, 2.), Err(Status::UNAVAILABLE));
            assert_eq!(a.remove_entity(other), Err(Status::UNAVAILABLE));
            assert_eq!(a.health(other), Err(Status::UNAVAILABLE));
            assert_eq!(
                a.add_effect(
                    other,
                    abi::MobEffect {
                        id: 1,
                        duration: 20,
                        amplifier: 0,
                        ambient: 0,
                        particles: 1,
                        icon: 1
                    }
                ),
                Err(Status::UNAVAILABLE)
            );
            assert_eq!(
                a.request_teleport(other, s.location, 0., 0., 0),
                Err(Status::UNAVAILABLE)
            );
        }
        assert_eq!(
            a.spawn_entity(s.entity_type, s.location),
            Err(Status::UNAVAILABLE)
        );
        assert_eq!(a.event_amount(), Err(Status::UNAVAILABLE));
        assert_eq!(a.set_event_amount(1), Err(Status::UNAVAILABLE));
        assert_eq!(a.event_items().err(), Some(Status::UNAVAILABLE));
        let at = abi::BlockPos { x: 8, y: -60, z: 8 };
        let dim = s.location.dimension;
        let state = a.find_block("minecraft:stone")?;
        assert_eq!(a.read_block(dim, at), Err(Status::UNAVAILABLE));
        assert_eq!(a.write_block(dim, at, state), Err(Status::UNAVAILABLE));
        assert_eq!(a.world_stats().err(), Some(Status::NOT_OWNED));
        // 主控送得到在线的玩家，生物不是。 / The master reaches online players; a mob is none.
        assert_eq!(a.title(id, "test", ""), Err(Status::NOT_OWNED));
        a.game_tick()?;
        a.island_random()?;
        a.set_island_value(7, "ok")?;
        assert_eq!(a.island_value(7)?, "ok");
        let item = a.new_item(items::STONE, 1)?;
        assert!(a.persistent_keys(item.target())?.is_empty());
        a.message(0, "test")?;
        a.score_display(0)?;
        a.edit_scoreboard(ScoreboardEdit::SetScore("dummy", "test", 2))?;
        a.run_global(1, 0)?;
        a.run_on_entity(s.uuid, 1, 1)?;
        Ok(())
    }
}
impl Plugin for Access {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [abi::ENTITY_HURT, abi::ENTITY_DEATH] {
            reg.event(kind, abi::NORMAL, false, 0)?;
        }
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_event(&self, e: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let (s, death) = match e.data {
            EventData::EntityHurt(h) => (h.subject, false),
            EventData::EntityDeath(d) => (d.subject, true),
            _ => unreachable!(),
        };
        let mode = *MODE.lock().unwrap();
        match mode {
            Mode::Edit => {
                assert!(!death);
                let info = self.0.damage_source()?;
                assert_eq!((info.original, info.editable), (1., 1));
                assert_eq!(self.0.event_damage()?, 1.);
                self.0.set_event_damage(0.25)?;
                assert_eq!(self.0.event_damage()?, 0.25);
            }
            Mode::Fail => {
                self.0.set_event_damage(0.25)?;
                CALLS.lock().unwrap().push((s.entity, death));
                e.set_cancelled(true);
                panic!("listener failure");
            }
            Mode::Revoke => {
                self.0.game_tick()?;
                LEASE.lock().unwrap().take().unwrap().revoke();
                assert_eq!(self.0.game_tick(), Err(Status::NO_CONTEXT));
                assert_eq!(self.0.run_global(1, 0), Err(Status::NO_CONTEXT));
            }
            Mode::Veto => {
                assert!(!death);
                assert_eq!(e.set_cancelled(true), Status::OK);
            }
            _ => self.check(s)?,
        }
        CALLS.lock().unwrap().push((s.entity, death));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Access, static_when = test);

#[test]
fn ordered_damage_permissions_and_callback_failure() {
    use Mode::*;
    // 失败后禁用的实例不会再进卸载回调，放在最后。
    // Disabled instances skip unload, so exercise failure last.
    for (threads, mode) in [
        (0, Check),
        (4, Check),
        (4, Veto),
        (0, Edit),
        (4, Edit),
        (4, Disable),
        (4, Expired),
        (4, Revoke),
        (4, Fail),
    ] {
        *MODE.lock().unwrap() = mode;
        CALLS.lock().unwrap().clear();
        let mut h = Harness::new_with_island_threads(2, false, 0);
        super::install_fixture(&mut h, bamboo_plugin_v1);
        h.ensure_loaded(&[ChunkPos::new(0, 0)]);
        if mode == Disable {
            h.world.plugins.as_ref().unwrap().hooks.disable();
        }
        let region = h.region();
        let bridge = region.plugins.as_ref().unwrap().bridge.clone();
        if matches!(mode, Expired | Revoke) {
            let lease = Arc::new(mc_bamboo_plugin::Lease::default());
            bridge.set_lease(lease.clone());
            if mode == Expired {
                lease.revoke();
            } else {
                *LEASE.lock().unwrap() = Some(lease);
            }
        }
        region.entities.set_entity_seeds(1234);
        let mut expected = Vec::new();
        for i in 0..8 {
            let mut victim =
                Entity::by_mob_type(MobType::Husk, Vec3::new(1.5 + 1.5 * i as f64, -58.85, 8.5));
            victim.remaining_fire_ticks = 20;
            victim.with_mob(|_, m| {
                m.health = 1.;
                m.no_ai = true;
            });
            victim.on_ground = false;
            victim.delta.y = -1.;
            let id = region.entities.spawn(victim) as u64 + 1;
            expected.push((id, false));
            if !matches!(mode, Veto | Edit) {
                expected.push((id, true));
            }
        }
        let (_, precise) = run_entity_ticks_with_mode(threads, region, None);
        assert_eq!(precise, threads == 0);
        let actual = CALLS.lock().unwrap().clone();
        if mode == Check {
            assert_eq!(actual, expected);
            assert_eq!(bridge.take().len(), 4 * expected.len());
        } else if matches!(mode, Veto | Edit) {
            assert_eq!(actual, expected);
        } else if mode == Revoke {
            assert_eq!(actual, &expected[..1]);
            assert!(bridge.take().is_empty());
        } else if mode == Fail {
            assert_eq!(actual, &expected[..1]);
            assert!(region.plugins.as_ref().unwrap().session.hooks.plugins()[0].disabled());
        } else {
            assert!(actual.is_empty());
        }
        for (id, _) in expected {
            assert_eq!(
                region
                    .entities
                    .get((id - 1) as i32)
                    .unwrap()
                    .kind
                    .mob()
                    .unwrap()
                    .health,
                match mode {
                    Veto => 1.,
                    Edit => 0.75,
                    _ => 0.,
                }
            );
        }
        h.shut_down();
    }
}

#[path = "ordered_events.rs"]
mod ordered_events;

mod melee {
    use super::*;
    static HITS: Mutex<Vec<(u64, bool)>> = Mutex::new(Vec::new());
    struct Count(Api);
    impl Plugin for Count {
        fn on_load(reg: &Registrar) -> Result<Self, Status> {
            reg.event(abi::ENTITY_HURT, abi::NORMAL, false, 0)?;
            Ok(Self(reg.api()))
        }
        fn on_enable(&self) -> Status {
            Status::OK
        }
        fn on_disable(&self) -> Status {
            Status::OK
        }
        fn on_event(&self, e: &mut Event<'_>, _: u64) -> Result<(), Status> {
            let EventData::EntityHurt(hit) = e.data else {
                unreachable!()
            };
            if hit.attacker != 0 {
                assert_eq!(
                    self.0.entity_subject(hit.attacker).err(),
                    Some(Status::UNAVAILABLE)
                );
                assert_eq!(self.0.health(hit.attacker), Err(Status::UNAVAILABLE));
            }
            HITS.lock()
                .unwrap()
                .push((hit.subject.entity, hit.attacker != 0));
            Ok(())
        }
    }
    bamboo_plugin::export_plugin!(Count, static_when = test);

    #[test]
    fn survival_replay_reports_each_hit_once() {
        let base = survival(false);
        assert_eq!(survival(true), base);
    }

    fn survival(listen: bool) -> (Entity, Entity, u32, i64) {
        use crate::world::PlayRequest;
        use mc_bamboo_protocol::packet::play::GameMode;
        let mut h = Harness::new(2);
        if listen {
            super::super::install_fixture(&mut h, bamboo_plugin_v1);
        } else if let Some(session) = h.world.plugins.take() {
            session.hooks.disable();
            h.world.master.global.plugin_timers = Default::default();
            let r = h.region();
            r.plugins = None;
            r.entities.hooks = Default::default();
            r.hook_mask = 0;
            r.extended_hooks = Default::default();
        }
        h.world
            .master
            .global
            .clock_named_mut("minecraft:overworld")
            .unwrap()
            .set_total_ticks(18000);
        h.world.publish_global();
        let c = h.join_and_settle("Survivor");
        for _ in 0..20 {
            h.tick();
        }
        h.set_entity_threads(4);
        let r = h.region();
        r.entities.set_entity_seeds(1234);
        r.random.source().set_seed(42);
        let player = r.players.get_mut(&c.id).unwrap();
        player.game_mode = GameMode::Survival;
        player.health.invulnerable_time = 0;
        player.attack_strength_ticker = 100;
        let pos = player.position();
        let mut attacker = Entity::by_mob_type(MobType::Husk, pos.add(Vec3::new(0.5, 0., 0.)));
        attacker.remaining_fire_ticks = 100;
        attacker.on_ground = true;
        attacker.with_mob(|_, m| m.target = Some(c.id.0));
        let hostile = r.entities.spawn(attacker);
        let mut target = Entity::cow(pos.add(Vec3::new(0., 0., 2.)));
        target.with_mob(|_, m| m.no_ai = true);
        let victim = r.entities.spawn(target);
        HITS.lock().unwrap().clear();
        h.request(&c, PlayRequest::Attack { entity_id: victim });
        h.tick();
        let r = h.region();
        let hp = r.players[&c.id].health.health;
        assert!(hp < 20.);
        let a = r.entities.get(hostile).unwrap();
        let b = r.entities.get(victim).unwrap();
        assert!(b.kind.mob().unwrap().health < 10.);
        if listen {
            assert_eq!(r.profiler.melee_preflight, (1, 1));
            assert_eq!(
                *HITS.lock().unwrap(),
                [(victim as u64 + 1, true), (hostile as u64 + 1, false)]
            );
        }
        let seed = r.random.source().seed();
        h.shut_down();
        (a, b, hp.to_bits(), seed)
    }
}

#[test]
fn ordered_damage_fallback_mask() {
    let mut h = Harness::new_with_island_threads(2, false, 0);
    let r = h.region();
    r.extended_hooks = Default::default();
    for kind in 0..128 {
        assert_eq!(
            abi::ENTITY_TABLE_EVENTS & (1 << kind) != 0,
            matches!(kind, 27 | 28 | 43),
            "table event {kind}"
        );
        assert_eq!(
            abi::ORDERED_ENTITY_EVENTS & (1 << kind) != 0,
            matches!(kind, 29 | 30 | 42 | 44 | 45 | 100 | 103 | 109..=114),
            "ordered event {kind}"
        );
        r.hook_mask = abi::ORDERED_DAMAGE_EVENTS | (1 << kind);
        assert_eq!(
            run_entity_ticks_with_mode(4, r, None).1,
            kind == 46,
            "event {kind}"
        );
    }
    for kind in 128..256 {
        assert_eq!(
            abi::ORDERED_EXTENDED_EVENTS & (1 << (kind - 128)) != 0,
            matches!(kind, 143..=146 | 148 | 157..=161 | 165 | 170..=173 | 205 | 206),
            "ordered event {kind}"
        );
        assert_eq!(
            abi::PRECISE_EXTENDED_EVENTS & (1 << (kind - 128)) != 0,
            matches!(kind, 163 | 164 | 166..=169 | 176),
            "event {kind}"
        );
    }
    r.extended_hooks = mc_bamboo_plugin::noop().extended_hooks();
    r.hook_mask = abi::ORDERED_DAMAGE_EVENTS;
    assert!(run_entity_ticks_with_mode(4, r, None).1);
}
