use super::*;
use crate::entity::{
    hooks::{self, BlockHooks, DEATH, EntityEvent, EntityHooks, HURT, Subject},
    mob::{DamageKind, DamageSource, MobType},
    parallel::{compute_with_decisions, ordered},
};
use mc_bamboo_data::items;
use mc_bamboo_protocol::packet::play::EquipmentSlot;
use std::{
    sync::{Arc, Barrier, Mutex},
    thread::{self, ThreadId},
    time::Duration,
};

struct Decisions {
    owner: ThreadId,
    events: Mutex<Vec<(i32, Option<u32>)>>,
    veto: bool,
}
impl BlockHooks for Decisions {
    fn entity_event(&self, subject: Subject, event: EntityEvent<'_>) -> bool {
        assert_eq!(thread::current().id(), self.owner);
        let amount = match event {
            EntityEvent::LivingHurt(_, amount) => Some(amount.get().to_bits()),
            EntityEvent::Hurt(_, amount) => Some(amount.to_bits()),
            EntityEvent::Death(_) => None,
            _ => unreachable!(),
        };
        self.events.lock().unwrap().push((subject.uid, amount));
        self.veto && amount.is_some()
    }
}

#[derive(Debug, PartialEq)]
struct Trace {
    events: Vec<(i32, Option<u32>)>,
    commands: Vec<Vec<Command>>,
    entities: Vec<Entity>,
}

fn run(threads: usize, mask: u64, veto: bool, passengers: bool) -> Trace {
    let mut level = TestLevel::new();
    level.entities_mut_for_test().set_entity_seeds(1234);
    let mut ticks = BlockTicks::new();
    let pool = WorkerPool::new("damage", threads).unwrap();
    let recorder = Arc::new(Decisions {
        owner: thread::current().id(),
        events: Mutex::default(),
        veto,
    });
    let hooks = EntityHooks::new(mask, recorder.clone());
    level.entities_mut_for_test().hooks = hooks.clone();
    let mut world = World::new(&mut level, &mut ticks);
    let mut expected = Vec::new();
    let mut ids = Vec::new();
    for i in 0..96 {
        let at = Vec3::new(
            4.5 + (i % 16) as f64 * 4.,
            65.15,
            4.5 + (i / 16) as f64 * 4.,
        );
        let mut e = Entity::by_mob_type(MobType::Husk, at);
        e.remaining_fire_ticks = 20;
        e.with_mob(|_, mob| {
            mob.no_ai = true;
            mob.health = 1.;
            if i == 0 {
                mob.equipment.set(
                    EquipmentSlot::OffHand,
                    ItemStack::new(items::TOTEM_OF_UNDYING, 1),
                );
            }
        });
        let uid = world.spawn_entity(e);
        ids.push(uid);
        if mask & HURT != 0 {
            expected.push((uid, true));
        }
        if mask & DEATH != 0 && !veto && i != 0 {
            expected.push((uid, false));
        }
    }
    let rider = if passengers {
        let mut e = Entity::cow(Vec3::new(8.5, 65., 4.5));
        e.remaining_fire_ticks = 20;
        e.with_mob(|_, m| m.no_ai = true);
        let rider = world.spawn_entity(e);
        assert!(world.start_riding_with_limit(rider, ids[0], 2));
        if mask & HURT != 0 {
            let after = expected.iter().rposition(|x| x.0 == ids[0]).unwrap();
            expected.insert(after + 1, (rider, true));
        }
        Some(rider)
    } else {
        None
    };
    world.begin_entity_tick();
    let blocks = flat_blocks();
    let computed = if mask != 0 {
        hooks.scope(|| compute_with_decisions(&blocks, level.entities_mut_for_test(), &pool).0)
    } else {
        compute(&blocks, level.entities_mut_for_test(), &pool)
    };
    let commands = computed
        .results
        .iter()
        .map(|row| row.commands.commands.clone())
        .collect();
    let mut world = World::new(&mut level, &mut ticks);
    hooks.scope(|| commit(computed, &mut world));
    let events = recorder.events.lock().unwrap().clone();
    let actual = events
        .iter()
        .map(|(id, amount)| (*id, amount.is_some()))
        .collect::<Vec<_>>();
    assert_eq!(actual, expected, "rider={rider:?}");
    assert_eq!(world.entity(ids[0]).unwrap().kind.mob().unwrap().health, 1.);
    assert_eq!(
        world.entity(ids[1]).unwrap().kind.mob().unwrap().health,
        if veto { 1. } else { 0. }
    );
    Trace {
        events,
        commands,
        entities: world.live_entities(),
    }
}

#[test]
fn commands_events_and_passengers_follow_batch_order() {
    for passengers in [false, true] {
        let base = run(1, 0, false, passengers);
        for veto in [false, true] {
            let reference = run(1, HURT | DEATH, veto, passengers);
            if !veto {
                assert_eq!(base.commands, reference.commands);
                assert_eq!(base.entities, reference.entities);
            }
            for workers in [2, 4, 7] {
                assert_eq!(run(workers, HURT | DEATH, veto, passengers), reference);
            }
        }
    }
    for mask in [HURT, DEATH] {
        let trace = run(4, mask, false, false);
        let base = run(4, 0, false, false);
        assert_eq!(trace.commands, base.commands);
        assert_eq!(trace.entities, base.entities);
    }
}

#[test]
fn rejected_burning_arrow_restores_fire_on_commit() {
    for veto in [true, false] {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let hooks = EntityHooks::new(
            HURT,
            Arc::new(Decisions {
                owner: thread::current().id(),
                events: Mutex::default(),
                veto,
            }),
        );
        level.entities_mut_for_test().hooks = hooks.clone();
        let mut world = World::new(&mut level, &mut ticks);
        let mut victim = Entity::cow(Vec3::new(3.5, 65., 0.5));
        victim.remaining_fire_ticks = 7;
        victim.with_mob(|_, m| m.no_ai = true);
        let uid = world.spawn_entity(victim);
        let mut arrow = Entity::arrow(Vec3::new(0.5, 66., 0.5));
        arrow.remaining_fire_ticks = 100;
        arrow.delta.x = 4.;
        let projectile = world.spawn_entity(arrow);
        world.begin_entity_tick();
        let pool = WorkerPool::new("arrow", 2).unwrap();
        hooks.scope(|| {
            let computed =
                compute_with_decisions(&flat_blocks(), level.entities_mut_for_test(), &pool).0;
            let mut world = World::new(&mut level, &mut ticks);
            commit(computed, &mut world);
            let target = world.entity(uid).unwrap();
            assert_eq!(target.remaining_fire_ticks, if veto { 6 } else { 100 });
            assert_eq!(target.kind.mob().unwrap().health == 10., veto);
            assert_eq!(world.entity(projectile).is_some(), veto);
        });
    }
}

fn ask(id: i32) -> bool {
    let s = Subject {
        uid: id,
        uuid: [0; 16],
        kind: 0,
        position: Vec3::default(),
    };
    let source = DamageSource::environment(DamageKind::Fall);
    hooks::detached(s, EntityEvent::Hurt(&source, 4.))
}

// 这两项测试把持岛线程和助手卡在同一个屏障上。正常调度在信箱忙时
// 允许持岛线程独自跑完全部任务，第一份任务就会等不到第二份。
// Both tests use a two-party barrier. The usual busy-mailbox fallback
// would run the jobs sequentially and leave the first job waiting forever.
fn rendezvous_pool(name: &str) -> WorkerPool {
    let mut pool = WorkerPool::new(name, 2).unwrap();
    pool.require_helper = true;
    pool
}

#[test]
fn unwinding_either_side_releases_the_pool_and_slots() {
    let pool = rendezvous_pool("panic");
    let owner = thread::current().id();
    let hooks = EntityHooks::new(
        HURT,
        Arc::new(Decisions {
            owner,
            events: Mutex::default(),
            veto: true,
        }),
    );
    for owner_panics in [true, false] {
        let barrier = Barrier::new(2);
        let job = || {
            barrier.wait();
            if (thread::current().id() == owner) == owner_panics {
                panic!("batch panic")
            }
            ask(1);
        };
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            hooks.scope(|| ordered::run(&pool, &hooks, vec![Box::new(job), Box::new(job)]));
        }));
        assert!(caught.is_err());
        let again = || {
            barrier.wait();
            assert!(ask(2));
        };
        hooks.scope(|| ordered::run(&pool, &hooks, vec![Box::new(again), Box::new(again)]));
    }
}

#[test]
fn slow_callback_leaves_a_shared_pool_available_to_other_islands() {
    struct Slow(Barrier);
    impl BlockHooks for Slow {
        fn entity_event(&self, _: Subject, _: EntityEvent<'_>) -> bool {
            self.0.wait();
            thread::sleep(Duration::from_millis(5));
            self.0.wait();
            true
        }
    }
    let pool = WorkerPool::new("shared", 2).unwrap();
    let slow = Arc::new(Slow(Barrier::new(2)));
    let hooks = EntityHooks::new(HURT, slow.clone());
    thread::scope(|s| {
        s.spawn(|| {
            slow.0.wait();
            let other = thread::current().id();
            let work = || assert_eq!(thread::current().id(), other);
            pool.run(vec![Box::new(work), Box::new(work)]);
            slow.0.wait();
        });
        hooks.scope(|| {
            ordered::run(
                &pool,
                &hooks,
                vec![Box::new(|| assert!(ask(1))), Box::new(|| ())],
            )
        });
    });
}

#[test]
fn assistant_handoffs_do_not_allocate_per_event() {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    struct Count(AtomicUsize);
    impl BlockHooks for Count {
        fn entity_event(&self, _: Subject, _: EntityEvent<'_>) -> bool {
            self.0.fetch_add(1, Relaxed);
            true
        }
    }
    let pool = rendezvous_pool("handoff");
    let count = Arc::new(Count(AtomicUsize::new(0)));
    let hooks = EntityHooks::new(hooks::ORDERED_COMPUTE, count.clone());
    let sync = Barrier::new(2);
    let owner = thread::current().id();
    for _ in 0..2 {
        let first = || {
            sync.wait();
        };
        let second = || {
            assert_ne!(thread::current().id(), owner);
            sync.wait();
            let mut layer = crate::entity::mob::effects::EffectInstance::new(1, 20);
            layer.hidden = Some(Box::new(layer.clone()));
            let subject = Subject {
                uid: 2,
                uuid: [1; 16],
                kind: 1,
                position: Vec3::default(),
            };
            let stack = mc_bamboo_protocol::item::ItemStack::new(1, 3);
            let forward = |id| {
                assert!(ask(id));
                let change = hooks::PotionChange::Restore(&layer, &layer);
                assert!(hooks::detached(subject, EntityEvent::Potion(change)));
                assert!(hooks::detached(
                    subject,
                    EntityEvent::Knockback(0.4, &std::cell::Cell::default())
                ));
                assert!(hooks::detached(subject, EntityEvent::Resurrect(None)));
                assert!(hooks::detached(
                    subject,
                    EntityEvent::ProjectileHit(
                        Some(id),
                        mc_bamboo_core::BlockPos::new(3, 4, 5),
                        None
                    )
                ));
                assert!(hooks::detached(
                    subject,
                    EntityEvent::ExplosionPrime(4., false)
                ));
                assert!(hooks::detached(
                    subject,
                    EntityEvent::Combust(hooks::CombustCause::Arrow, Some(id), 100)
                ));
                assert!(hooks::detached(subject, EntityEvent::Split(4, 3)));
                assert!(hooks::detached(
                    subject,
                    EntityEvent::Tame(Some(id), [3; 16])
                ));
                assert!(hooks::detached(
                    subject,
                    EntityEvent::Unleash(Some(id), hooks::UnleashReason::Distance)
                ));
                assert!(hooks::detached(subject, EntityEvent::Swim(true)));
                assert!(hooks::detached(subject, EntityEvent::Career(3, 0)));
                assert!(hooks::detached(subject, EntityEvent::Pickup(id, &stack)));
                assert!(hooks::detached(subject, EntityEvent::ItemDespawn(&stack)));
                assert!(hooks::detached(
                    subject,
                    EntityEvent::Fish(
                        id,
                        mc_bamboo_core::Hand::Off,
                        crate::block_hooks::FishState::Bite
                    )
                ));
                assert!(hooks::detached(
                    subject,
                    EntityEvent::Target(None, Some(id))
                ));
                assert!(hooks::detached(
                    subject,
                    EntityEvent::Teleport(Vec3::default())
                ));
            };
            forward(0);
            let (_, allocations) = crate::alloc_count::allocations(|| {
                for i in 1..=256 {
                    forward(i);
                }
            });
            assert_eq!(allocations, 0);
        };
        hooks.scope(|| ordered::run(&pool, &hooks, vec![Box::new(first), Box::new(second)]));
    }
    assert_eq!(count.0.load(Relaxed), 514 * 17);
}

/// 箭和三叉戟在计算阶段打中生物：武器、改过的击退和「伤害结算了」都要送到持岛线程，顺序和结果与
/// 线程数无关。
/// Arrows and tridents strike mobs during the compute phase: weapon, replaced knockback and the
/// damage report all reach the island thread, with order and outcome independent of threads.
#[test]
fn weapons_vectors_and_damage_reports_follow_batch_order() {
    use crate::entity::EntityKind;
    type Heard = (i32, &'static str, Option<i32>, u32);
    struct Record(ThreadId, Mutex<Vec<Heard>>);
    impl BlockHooks for Record {
        fn entity_event(&self, subject: Subject, event: EntityEvent<'_>) -> bool {
            assert_eq!(thread::current().id(), self.0);
            let EntityEvent::Knockback(strength, by) = event else {
                unreachable!("every damage event carries a weapon")
            };
            by.set(Vec3::new(0., 0.25, -1.));
            let heard = (subject.uid, "knockback", None, (strength as f32).to_bits());
            self.1.lock().unwrap().push(heard);
            false
        }
        fn attack_event(
            &self,
            subject: Subject,
            event: EntityEvent<'_>,
            weapon: hooks::Weapon<'_>,
        ) -> bool {
            assert_eq!(thread::current().id(), self.0);
            let (name, value) = match event {
                EntityEvent::Hurt(_, amount) => ("hurt", amount),
                EntityEvent::LivingHurt(_, amount) => ("hurt", amount.get()),
                EntityEvent::Damaged(_, hit) => ("damaged", hit.dealt),
                _ => unreachable!(),
            };
            let item = weapon().map(|stack| stack.item);
            self.1
                .lock()
                .unwrap()
                .push((subject.uid, name, item, value.to_bits()));
            false
        }
    }
    let run = |threads: usize| {
        let mut level = TestLevel::new();
        level.entities_mut_for_test().set_entity_seeds(77);
        let mut ticks = BlockTicks::new();
        let record = Arc::new(Record(thread::current().id(), Mutex::default()));
        let hooks = EntityHooks::new(
            HURT | hooks::DAMAGED | hooks::KNOCKBACK | hooks::WEAPON,
            record.clone(),
        );
        level.entities_mut_for_test().hooks = hooks.clone();
        let mut world = World::new(&mut level, &mut ticks);
        let mut cows = Vec::new();
        for i in 0..24 {
            let z = 0.5 + 4. * f64::from(i);
            let mut cow = Entity::cow(Vec3::new(3.5, 65., z));
            cow.with_mob(|_, m| m.no_ai = true);
            cows.push(world.spawn_entity(cow));
            let from = Vec3::new(0.5, 66., z);
            let mut shot = if i % 2 == 0 {
                Entity::arrow(from)
            } else {
                Entity::trident(from)
            };
            let EntityKind::Arrow(arrow) = &mut shot.kind else {
                unreachable!()
            };
            if i % 2 == 0 {
                arrow.weapon = Some(ItemStack::new(items::BOW, 1));
            } else {
                arrow.pickup_item = ItemStack::new(items::TRIDENT, 1);
            }
            shot.delta.x = 4.;
            world.spawn_entity(shot);
        }
        world.begin_entity_tick();
        let pool = WorkerPool::new("weapons", threads).unwrap();
        hooks.scope(|| {
            let computed =
                compute_with_decisions(&flat_blocks(), level.entities_mut_for_test(), &pool).0;
            commit(computed, &mut World::new(&mut level, &mut ticks));
        });
        let world = World::new(&mut level, &mut ticks);
        let heard = record.1.lock().unwrap().clone();
        (cows, heard, world.live_entities())
    };
    let (cows, heard, entities) = run(1);
    for (i, &cow) in cows.iter().enumerate() {
        let mine: Vec<_> = heard.iter().filter(|h| h.0 == cow).collect();
        let item = Some(if i % 2 == 0 {
            items::BOW
        } else {
            items::TRIDENT
        });
        let names: Vec<_> = mine.iter().map(|h| h.1).collect();
        assert_eq!(names, ["hurt", "knockback", "damaged"], "{i}");
        for h in &mine {
            let expected = if h.1 == "knockback" { None } else { item };
            assert_eq!(h.2, expected, "{i} {h:?}");
        }
    }
    // 改过的击退真落在了牛身上。 / The replaced knockback really reached the cows.
    let pushed = |uid| entities.iter().any(|e| e.id == uid && e.delta.z < -0.5);
    assert!(cows.iter().all(|&cow| pushed(cow)));
    for workers in [2, 4, 7] {
        assert_eq!(
            run(workers),
            (cows.clone(), heard.clone(), entities.clone())
        );
    }
}
