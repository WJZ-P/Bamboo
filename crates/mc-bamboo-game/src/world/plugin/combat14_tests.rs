//! 1.4 的实体数据、伤害、骑乘、传送和战斗事件。脚本插件在岛上跑测试给的闭包；监听器里断言失败会被
//! 当成插件出错吞掉，所以闭包只把看到的东西交出来，由测试断言。
//!
//! Contract 1.4 entity data, damage, riding, teleports and combat events. A scripted plugin runs
//! the test's closures on the island. A failed assertion inside a callback would be swallowed as
//! a plugin fault, so closures only hand back what they saw and the test asserts.
use super::super::tests::{Client, Frame, Harness};
use super::*;
use bamboo_plugin::{Api, DataTarget, Event, EventData, Plugin, Registrar, Status, Tag, abi};
use mc_bamboo_blocks::entity::{Entity, mob::MobType};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::{items, registries::entity_type};
use mc_bamboo_protocol::packet::play::EquipmentSlot;
use mc_bamboo_protocol::{item::ItemStack, packet::play::ClientCommandKind};
use std::sync::{Arc, Mutex, MutexGuard};

type Act = Box<dyn FnOnce(Api, u64) + Send>;
type Hear = Arc<dyn Fn(Api, &mut Event<'_>) + Send + Sync>;
static TURN: Mutex<()> = Mutex::new(());
static ACT: Mutex<Option<Act>> = Mutex::new(None);
static HEAR: Mutex<Option<Hear>> = Mutex::new(None);
/// 回执：标签、真是办成、落地时的玩家句柄。 / Receipts: tag, whether done, the player handle.
static RECEIPTS: Mutex<Vec<(u64, bool, u64)>> = Mutex::new(Vec::new());

const EVENTS: [u16; 14] = [
    abi::ENTITY_DROP_ITEM,
    abi::PLAYER_TELEPORT,
    abi::CHANGE_DIMENSION,
    abi::PLAYER_DEATH,
    abi::PLAYER_HURT,
    abi::PLAYER_VELOCITY,
    abi::ENTITY_SPAWN,
    abi::ENTITY_HURT,
    abi::ENTITY_DEATH,
    abi::ENTITY_KNOCKBACK,
    abi::PROJECTILE_HIT,
    abi::ENTITY_DROPS,
    abi::ENTITY_DAMAGED,
    abi::PLAYER_DYING,
];

struct Script(Api);
impl Plugin for Script {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        reg.command("act", 0, 0)?;
        for event in EVENTS {
            reg.event(event, abi::NORMAL, false, 0)?;
        }
        reg.event(abi::ENTITY_LOADED, abi::NORMAL, false, 0)?;
        Ok(Self(reg.api()))
    }
    fn on_enable(&self) -> Status {
        Status::OK
    }
    fn on_disable(&self) -> Status {
        Status::OK
    }
    fn on_command(&self, player: u64, _: &str, _: u64) -> Result<(), Status> {
        let act = ACT.lock().unwrap().take();
        if let Some(act) = act {
            act(self.0, player);
        }
        Ok(())
    }
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let hear = HEAR.lock().unwrap().clone();
        if let Some(hear) = hear {
            hear(self.0, event);
        }
        Ok(())
    }
    fn on_task(&self, player: u64, user: u64) -> Result<(), Status> {
        RECEIPTS.lock().unwrap().push((user, true, player));
        Ok(())
    }
    fn on_retired(&self, user: u64) -> Result<(), Status> {
        let reason = u64::from(self.0.retire_reason()?);
        RECEIPTS.lock().unwrap().push((user, false, reason));
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Script, static_when = test);

fn lock() -> MutexGuard<'static, ()> {
    let guard = TURN.lock().unwrap_or_else(|e| e.into_inner());
    *ACT.lock().unwrap() = None;
    *HEAR.lock().unwrap() = None;
    RECEIPTS.lock().unwrap().clear();
    guard
}

/// 客户端报过「加载完了」才会受伤。 / Players take damage only once the client has loaded.
fn join(h: &mut Harness, name: &str) -> Client {
    let c = h.join_and_settle(name);
    h.load_player(&c);
    h.tick();
    let p = h.player_region(&c).players.get_mut(&c.id).unwrap();
    p.game_mode = mc_bamboo_protocol::packet::play::GameMode::Survival;
    c
}

/// 测试世界的地面。 / The ground of the test world.
const GROUND: f64 = -60.0;

fn install(h: &mut Harness) {
    if let Some(s) = h.world.plugins.take() {
        s.hooks.disable();
        h.world.master.global.plugin_timers = Default::default();
    }
    let mut loader = mc_bamboo_plugin::Loader::default();
    unsafe {
        loader
            .register("script", std::path::Path::new("."), bamboo_plugin_v1())
            .unwrap();
    }
    h.world.install_plugins(loader.freeze().unwrap(), true);
}

/// 单岛、两岛齐步、两岛两条线程。 / One island, two in lockstep, two on two threads.
const MODES: [Option<usize>; 3] = [None, Some(0), Some(2)];
fn harness(mode: Option<usize>) -> Harness {
    let mut h = match mode {
        None => Harness::new_with_island_threads(2, true, 0),
        Some(threads) => Harness::new_islands(2, threads),
    };
    install(&mut h);
    h
}

fn hear(f: impl Fn(Api, &mut Event<'_>) + Send + Sync + 'static) {
    *HEAR.lock().unwrap() = Some(Arc::new(f));
}
fn deaf() {
    *HEAR.lock().unwrap() = None;
}

/// 让 `c` 的岛跑一段插件代码，拿回结果。 / Run plugin code on `c`'s island and take its result.
#[track_caller]
fn act<T: Send + 'static>(
    h: &mut Harness,
    c: &Client,
    f: impl FnOnce(Api, u64) -> T + Send + 'static,
) -> T {
    let out = Arc::new(Mutex::new(None));
    let slot = out.clone();
    *ACT.lock().unwrap() = Some(Box::new(move |api, p| {
        let value = f(api, p);
        *slot.lock().unwrap() = Some(value);
    }));
    h.request(c, PlayRequest::unsigned_command("act"));
    for _ in 0..4 {
        h.tick();
        if let Some(value) = out.lock().unwrap().take() {
            return value;
        }
    }
    panic!("the scripted command never finished");
}

type Log<T> = Arc<Mutex<Vec<T>>>;
fn seen<T: Send + 'static>() -> (Log<T>, Log<T>) {
    let list = Arc::new(Mutex::new(Vec::new()));
    (list.clone(), list)
}

fn at(p: Vec3, dim: DimId) -> abi::Location {
    abi::Location {
        dimension: dim.index() as u64,
        x: p.x,
        y: p.y,
        z: p.z,
    }
}
fn handle(uid: i32) -> u64 {
    crate::plugin::handle(PlayerId(uid))
}
fn uid_of(handle: u64) -> i32 {
    (handle - 1) as i32
}
fn apart(a: Vec3, b: Vec3) -> f64 {
    (a.x - b.x).hypot(a.z - b.z)
}
fn mob(h: &mut Harness, c: &Client, kind: MobType, offset: Vec3) -> i32 {
    let position = h.player(c).position().add(offset);
    let mut entity = Entity::by_mob_type(kind, position);
    entity.with_mob(|_, mob| mob.no_ai = true);
    h.player_region(c).entities.spawn(entity)
}
fn compound(fields: impl IntoIterator<Item = (&'static str, Tag)>) -> Tag {
    Tag::Compound(
        fields
            .into_iter()
            .map(|(name, tag)| (name.to_owned(), tag))
            .collect(),
    )
}
fn uuid_tag(bytes: [u8; 16]) -> Tag {
    Tag::IntArray(
        bytes
            .chunks(4)
            .map(|c| i32::from_be_bytes(c.try_into().unwrap()))
            .collect(),
    )
}
fn away(h: &mut Harness, name: &str) -> Client {
    let c = h.join_and_settle(name);
    h.move_to(&c, 408.5, 8.5);
    h.receive_all_chunks(&c);
    c
}
fn magic() -> i32 {
    mc_bamboo_blocks::entity::mob::DamageKind::Magic
        .registry_id()
        .unwrap()
}
fn melee() -> i32 {
    mc_bamboo_blocks::entity::mob::DamageKind::MobAttack
        .registry_id()
        .unwrap()
}
fn hit(kind: i32) -> abi::DamageSpec {
    abi::DamageSpec {
        damage_type: kind,
        ..Default::default()
    }
}
fn arm(h: &mut Harness, c: &Client, item: i32) {
    let p = h.player_region(c).players.get_mut(&c.id).unwrap();
    let slot = p.inventory.hand_slot(mc_bamboo_core::Hand::Main);
    p.inventory.slots[slot] = ItemStack::new(item, 1);
}

#[test]
fn entity_data_goes_in_and_out_without_duplicate_or_broken_entities() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let here = at(
            h.player(&c).position().add(Vec3::new(2.0, 0.0, 0.0)),
            DimId::Overworld,
        );
        let pig = mob(&mut h, &c, MobType::Pig, Vec3::new(0.0, 0.0, 3.0));
        let taken = h.player_region(&c).entities.public_at(pig).unwrap().uuid;
        let own = *c.uuid.as_bytes();

        let spider = act(&mut h, &c, move |api, _| {
            let rider = compound([
                ("id", Tag::String("minecraft:skeleton".into())),
                ("NoAI", Tag::Byte(1)),
            ]);
            let data = compound([
                ("Health", Tag::Float(7.0)),
                ("NoAI", Tag::Byte(1)),
                ("Passengers", Tag::List(vec![rider])),
            ]);
            api.spawn_entity_data(entity_type::SPIDER, here, 90.0, 10.0, &data)
        })
        .unwrap();
        let (health, riders) = act(&mut h, &c, move |api, _| {
            let data = api.entity_data(spider).unwrap();
            let Tag::Compound(fields) = data else {
                panic!()
            };
            let health = fields.iter().find(|(k, _)| k == "Health").cloned();
            (health, api.passengers_of(spider))
        });
        assert_eq!(health, Some(("Health".into(), Tag::Float(7.0))));
        let rider = riders.unwrap()[0];
        assert_eq!(rider.kind, abi::DATA_ENTITY);

        // 和已有的（包括玩家）重复的 UUID、树里自己重复的、写坏的，都不会生成出来。
        // UUIDs already taken (a player's included), repeated within the tree, or broken data
        // produce nothing.
        let count = |h: &mut Harness| h.player_region(&c).entities.iter_public().count();
        let before = count(&mut h);
        for bad in [
            compound([("UUID", uuid_tag(taken))]),
            compound([("UUID", uuid_tag(own))]),
            compound([(
                "Passengers",
                Tag::List(vec![compound([
                    ("id", Tag::String("minecraft:pig".into())),
                    ("UUID", uuid_tag(taken)),
                ])]),
            )]),
            compound([
                ("UUID", uuid_tag([7; 16])),
                (
                    "Passengers",
                    Tag::List(vec![compound([
                        ("id", Tag::String("minecraft:pig".into())),
                        ("UUID", uuid_tag([7; 16])),
                    ])]),
                ),
            ]),
        ] {
            let shown = format!("{mode:?} {bad:?}");
            let made = act(&mut h, &c, move |api, _| {
                api.spawn_entity_data(entity_type::PIG, here, 0.0, 0.0, &bad)
            });
            if let Ok(root) = made {
                // 树里自己重复的：官方留下根、丢掉重复的那个乘客。
                // Repeated within the tree: vanilla keeps the root and drops the double.
                let r = h.player_region(&c);
                let row = r.entities.public_at(uid_of(root)).unwrap();
                assert_eq!(row.uuid, [7; 16], "{shown}");
                assert!(row.passengers.is_empty(), "{shown}");
                r.entities.remove(uid_of(root));
            }
            assert_eq!(count(&mut h), before, "{shown}");
        }
        let nan = act(&mut h, &c, move |api, _| {
            let motion = Tag::List(vec![Tag::Double(f64::NAN); 3]);
            api.spawn_entity_data(
                entity_type::PIG,
                here,
                0.0,
                0.0,
                &compound([
                    ("Motion", motion),
                    ("Health", Tag::Float(f32::NAN)),
                    ("NoAI", Tag::Byte(1)),
                ]),
            )
        });
        assert_eq!(nan, Err(Status::INVALID));

        let results = act(&mut h, &c, move |api, p| {
            let empty = compound([]);
            let pos = Tag::List(vec![Tag::Double(0.0); 3]);
            let merge = |tag: Tag| api.merge_entity_data(spider, &tag);
            [
                api.spawn_entity_data(entity_type::PLAYER, here, 0.0, 0.0, &empty)
                    .map(|_| ()),
                api.spawn_entity_data(-1, here, 0.0, 0.0, &empty)
                    .map(|_| ()),
                api.spawn_entity_data(entity_type::PIG, here, f32::NAN, 0.0, &empty)
                    .map(|_| ()),
                api.spawn_entity_data(entity_type::PIG, here, 0.0, 0.0, &Tag::Int(1))
                    .map(|_| ()),
                api.entity_data(p).map(|_| ()),
                api.merge_entity_data(p, &empty),
                merge(compound([("UUID", uuid_tag([9; 16]))])),
                merge(compound([("Pos", pos)])),
                merge(compound([("Passengers", Tag::List(vec![]))])),
                merge(compound([("Health", Tag::Float(f32::INFINITY))])),
                merge(compound([
                    ("CustomName", Tag::String("Eight".into())),
                    ("Health", Tag::Float(5.0)),
                ])),
                api.set_entity_rotation(p, Some(1.0), None, None),
                api.set_entity_rotation(spider, Some(45.0), None, Some(60.0)),
                api.set_entity_rotation(handle(1 << 30), Some(1.0), None, None),
            ]
        });
        use Status as S;
        assert_eq!(
            results,
            [
                Err(S::REFUSED),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Ok(()),
                Err(S::INVALID),
                Ok(()),
                Err(S::NOT_OWNED),
            ],
            "{mode:?}"
        );
        let uid = uid_of(spider);
        let row = h.player_region(&c).entities.public_at(uid).unwrap().clone();
        let mc_bamboo_blocks::entity::KindPublic::Mob(public) = &row.kind else {
            panic!()
        };
        assert_eq!(
            (row.yaw, public.health, row.passengers.len()),
            (45.0, 5.0, 1)
        );

        // 监听器拦下的生成。 / A spawn vetoed by a listener.
        hear(|_, e| {
            if matches!(e.data, EventData::EntitySpawn(_)) {
                e.set_cancelled(true);
            }
        });
        let vetoed = act(&mut h, &c, move |api, _| {
            api.spawn_entity_data(entity_type::PIG, here, 0.0, 0.0, &compound([]))
        });
        assert_eq!(vetoed, Err(Status::REFUSED));
        deaf();

        if mode.is_some() {
            let far = away(&mut h, "Remote");
            let cow = mob(&mut h, &far, MobType::Cow, Vec3::new(1.0, 0.0, 0.0));
            let there = at(h.player(&far).position(), DimId::Overworld);
            let below = abi::Location {
                y: there.y - 3.0,
                ..there
            };
            let remote = act(&mut h, &c, move |api, _| {
                let cow = handle(cow);
                let hero = DataTarget::entity(cow);
                [
                    api.spawn_entity_data(entity_type::PIG, there, 0.0, 0.0, &compound([]))
                        .map(|_| ()),
                    api.entity_data(cow).map(|_| ()),
                    api.merge_entity_data(cow, &compound([])),
                    api.set_entity_rotation(cow, Some(1.0), None, None),
                    api.damage(hero, 1.0, hit(magic())).map(|_| ()),
                    api.push(hero, abi::Velocity::default()),
                    api.raycast_block(there, below, 0).map(|_| ()),
                    api.is_free(DataTarget::entity(spider), there).map(|_| ()),
                    api.teleport(hero, there, 0.0, 0.0, 0, 1),
                    api.mount(hero, None),
                    api.vehicle_of(hero).map(|_| ()),
                    api.passengers_of(cow).map(|_| ()),
                    api.leashed_by(hero).map(|_| ()),
                ]
            });
            assert_eq!(remote, [Err(Status::NOT_OWNED); 13], "{mode:?}");
        }
        h.shut_down();
    }
}

#[test]
fn damage_runs_the_hurt_flow_and_honours_its_flags() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let pig = mob(&mut h, &c, MobType::Pig, Vec3::new(2.0, 0.0, 0.0));
        let (log, hits) = seen();
        hear(move |_, e| {
            if let EventData::EntityDamaged(d) = e.data {
                log.lock().unwrap().push((
                    d.target.kind,
                    d.damage_type,
                    d.dealt,
                    d.killed,
                    d.attacker,
                ));
            }
        });
        let results = act(&mut h, &c, move |api, p| {
            let pig = DataTarget::entity(handle(pig));
            let mut again = hit(magic());
            again.flags = abi::DAMAGE_IGNORE_COOLDOWN;
            let mut bad = hit(magic());
            bad.flags = 1 << 20;
            [
                api.damage(pig, 3.0, hit(magic())),
                // 无敌帧里同样大的一下打不进。 / An equal hit inside the cooldown does nothing.
                api.damage(pig, 3.0, hit(magic())),
                api.damage(pig, 1.0, again),
                api.damage(pig, 1.0, bad),
                api.damage(pig, -1.0, hit(magic())),
                api.damage(pig, f32::NAN, hit(magic())),
                api.damage(pig, 1.0, hit(-5)),
                api.damage(DataTarget::player(p), 2.0, hit(magic())),
                api.damage(
                    pig,
                    1.0,
                    abi::DamageSpec {
                        attacker: 77_777_777,
                        ..again
                    },
                ),
            ]
        });
        assert_eq!(
            results,
            [
                Ok(3.0),
                Err(Status::REFUSED),
                Ok(1.0),
                Err(Status::INVALID),
                Err(Status::INVALID),
                Err(Status::INVALID),
                Err(Status::INVALID),
                Ok(2.0),
                Err(Status::NOT_OWNED),
            ],
            "{mode:?}"
        );
        assert_eq!(
            *hits.lock().unwrap(),
            [
                (abi::DATA_ENTITY, magic(), 3.0, 0, 0),
                (abi::DATA_ENTITY, magic(), 1.0, 0, 0),
                (abi::DATA_PLAYER, magic(), 2.0, 0, 0),
            ],
            "{mode:?}"
        );

        // 击退：`DAMAGE_FROM` 定方向，`DAMAGE_NO_KNOCKBACK` 不动，监听器改得动。
        // Knockback: `DAMAGE_FROM` sets the direction, `DAMAGE_NO_KNOCKBACK` none, listeners
        // may replace it.
        let speed =
            |h: &mut Harness, uid: i32| h.player_region(&c).entities.public_at(uid).unwrap().delta;
        for (flags, replace) in [
            (abi::DAMAGE_FROM, false),
            (abi::DAMAGE_FROM | abi::DAMAGE_NO_KNOCKBACK, false),
            (abi::DAMAGE_FROM, true),
        ] {
            let cow = mob(&mut h, &c, MobType::Cow, Vec3::new(3.0, 0.0, 3.0));
            let from = h
                .player_region(&c)
                .entities
                .public_at(cow)
                .unwrap()
                .position;
            hear(move |api, e| {
                if replace && matches!(e.data, EventData::EntityKnockback(_)) {
                    let _ = api.set_event_vector(abi::Velocity {
                        x: 0.0,
                        y: 0.5,
                        z: -1.0,
                    });
                }
            });
            let (dealt, delta) = act(&mut h, &c, move |api, _| {
                let target = DataTarget::entity(handle(cow));
                let dealt = api.damage(
                    target,
                    1.0,
                    abi::DamageSpec {
                        x: from.x - 1.0,
                        y: from.y,
                        z: from.z,
                        flags,
                        ..hit(melee())
                    },
                );
                (dealt, api.entity_velocity(handle(cow)))
            });
            assert_eq!(dealt, Ok(1.0));
            let delta = delta.unwrap();
            if replace {
                assert!(delta.z < -0.5 && delta.x == 0.0, "{delta:?}");
            } else if flags & abi::DAMAGE_NO_KNOCKBACK != 0 {
                assert_eq!((delta.x, delta.z), (0.0, 0.0));
            } else {
                assert!(delta.x > 0.1, "{delta:?}");
            }
            let _ = speed(&mut h, cow);
        }

        // 取消受伤：不掉血、没有 206。套太多层的 `damage` 被拒，不会把栈跑爆。
        // Cancelling the hurt costs nothing and reports no 206. `damage` nested too deep is
        // refused rather than overflowing the stack.
        let (log, hits) = seen();
        hear(move |api, e| match e.data {
            EventData::EntityHurt(_) => {
                e.set_cancelled(true);
            }
            EventData::PlayerHurt(hurt) => {
                let mut again = hit(magic());
                again.flags = abi::DAMAGE_IGNORE_COOLDOWN;
                let inner = api.damage(DataTarget::player(hurt.player), 0.5, again);
                log.lock().unwrap().push(inner);
            }
            EventData::EntityDamaged(d) if d.target.kind == abi::DATA_ENTITY => {
                log.lock().unwrap().push(Ok(-1.0));
            }
            _ => {}
        });
        let (mob_hit, _) = act(&mut h, &c, move |api, p| {
            let mut again = hit(magic());
            again.flags = abi::DAMAGE_IGNORE_COOLDOWN;
            (
                api.damage(DataTarget::entity(handle(pig)), 2.0, again),
                api.damage(DataTarget::player(p), 1.0, again),
            )
        });
        assert_eq!(mob_hit, Err(Status::REFUSED));
        let hits = std::mem::take(&mut *hits.lock().unwrap());
        assert!(!hits.contains(&Ok(-1.0)), "{hits:?}");
        assert!(
            !hits.is_empty() && hits.iter().all(Result::is_err),
            "{hits:?}"
        );
        assert!(!h.player(&c).dead);
        deaf();
        h.shut_down();
    }
}

#[test]
fn weapons_reach_the_events_they_struck() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let victim = join(&mut h, "Victim");
        arm(&mut h, &c, items::DIAMOND_SWORD);
        let pig = mob(&mut h, &c, MobType::Pig, Vec3::new(2.0, 0.0, 0.0));
        let zombie = mob(&mut h, &c, MobType::Zombie, Vec3::new(0.0, 0.0, 2.0));
        h.player_region(&c).entities.with_mut(zombie, |e| {
            e.with_mob(|_, m| {
                m.equipment
                    .set(EquipmentSlot::MainHand, ItemStack::new(items::IRON_AXE, 1));
            });
        });
        let (log, weapons) = seen();
        hear(move |api, e| {
            let kind = match e.data {
                EventData::EntityHurt(_) => abi::ENTITY_HURT,
                EventData::EntityDeath(_) => abi::ENTITY_DEATH,
                EventData::PlayerHurt(_) => abi::PLAYER_HURT,
                EventData::EntityDamaged(_) => abi::ENTITY_DAMAGED,
                EventData::EntityKnockback(_) => abi::ENTITY_KNOCKBACK,
                _ => return,
            };
            let item = api
                .event_weapon()
                .and_then(|item| item.info(api))
                .map(|item| item.id);
            log.lock().unwrap().push((kind, item));
        });
        let victim_id = victim.id.0;
        act(&mut h, &c, move |api, p| {
            let by = |attacker| abi::DamageSpec {
                attacker,
                ..hit(melee())
            };
            let _ = api.damage(DataTarget::entity(handle(pig)), 100.0, by(p));
            let _ = api.damage(
                DataTarget::player(handle(victim_id)),
                1.0,
                by(handle(zombie)),
            );
            let _ = api.damage(DataTarget::entity(handle(zombie)), 1.0, hit(magic()));
        });
        use Status as S;
        let sword = Ok(items::DIAMOND_SWORD);
        assert_eq!(
            *weapons.lock().unwrap(),
            [
                (abi::ENTITY_HURT, sword),
                (abi::ENTITY_KNOCKBACK, Err(S::UNAVAILABLE)),
                (abi::ENTITY_DAMAGED, sword),
                (abi::ENTITY_DEATH, sword),
                (abi::PLAYER_HURT, Ok(items::IRON_AXE)),
                (abi::ENTITY_KNOCKBACK, Err(S::UNAVAILABLE)),
                (abi::ENTITY_DAMAGED, Ok(items::IRON_AXE)),
                (abi::ENTITY_HURT, Err(S::NOT_FOUND)),
                (abi::ENTITY_DAMAGED, Err(S::NOT_FOUND)),
            ],
            "{mode:?}"
        );
        // 事件外没有武器、没有可改的向量、没有死亡结果。
        // Outside an event there is no weapon, vector or death outcome.
        deaf();
        let outside = act(&mut h, &c, |api, _| {
            [
                api.event_weapon().map(|_| ()),
                api.set_event_vector(abi::Velocity::default()),
                api.set_death_outcome(0),
            ]
        });
        assert_eq!(outside, [Err(S::UNAVAILABLE); 3]);
        h.shut_down();
    }
}

#[test]
fn drops_can_be_changed_for_mobs_and_players() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let pig = mob(&mut h, &c, MobType::Pig, Vec3::new(3.0, 0.0, 0.0));
        let (log, asked) = seen();
        hear(move |api, e| {
            if let EventData::EntityDrops(drops) = e.data {
                let items: Vec<_> = api
                    .event_items()
                    .unwrap_or_default()
                    .iter()
                    .map(|item| (item.id, item.count))
                    .collect();
                let refused = e.set_cancelled(true);
                let gold = abi::Item {
                    id: items::GOLD_INGOT,
                    count: 2,
                };
                log.lock().unwrap().push((
                    drops.subject.entity_type,
                    drops.attacker,
                    items,
                    api.event_amount(),
                    refused,
                    api.set_event_items(&[gold]),
                    api.set_event_amount(-1),
                    api.set_event_amount(40),
                ));
            }
        });
        act(&mut h, &c, move |api, p| {
            let spec = abi::DamageSpec {
                attacker: p,
                ..hit(melee())
            };
            let _ = api.damage(DataTarget::entity(handle(pig)), 100.0, spec);
        });
        for _ in 0..30 {
            h.tick();
        }
        let ground = |h: &mut Harness| {
            let mut gold = 0;
            let mut other = 0;
            let mut xp = 0;
            for row in h.player_region(&c).entities.iter_public() {
                match &row.kind {
                    mc_bamboo_blocks::entity::KindPublic::Item { stack, .. } => {
                        if stack.item == items::GOLD_INGOT {
                            gold += stack.count;
                        } else {
                            other += stack.count;
                        }
                    }
                    mc_bamboo_blocks::entity::KindPublic::ExperienceOrb { .. } => xp += 1,
                    _ => {}
                }
            }
            (gold, other, xp > 0)
        };
        {
            let asked = asked.lock().unwrap();
            assert_eq!(asked.len(), 1, "{mode:?} {asked:?}");
            let (kind, attacker, _, xp, cancel, items, negative, amount) = &asked[0];
            assert_eq!((*kind, *attacker), (entity_type::PIG, handle(c.id.0)));
            assert!(matches!(xp, Ok(1..=3)), "{xp:?}");
            assert_ne!(*cancel, Status::OK);
            assert_eq!(
                (items, negative, amount),
                (&Ok(()), &Err(Status::INVALID), &Ok(()))
            );
        }
        // 金锭可能被旁边的玩家捡走。 / The player may have picked the gold up.
        let carried: i32 = h
            .player(&c)
            .inventory
            .slots
            .iter()
            .filter(|s| s.item == items::GOLD_INGOT)
            .map(|s| s.count)
            .sum();
        let (gold, other, _) = ground(&mut h);
        assert_eq!((gold + carried, other), (2, 0), "{mode:?}");

        asked.lock().unwrap().clear();
        arm(&mut h, &c, items::DIAMOND);
        act(&mut h, &c, |api, p| {
            let _ = api.damage(DataTarget::player(p), 1000.0, hit(magic()));
        });
        h.tick();
        assert!(h.player(&c).dead);
        let asked = asked.lock().unwrap();
        assert_eq!(asked.len(), 1, "{mode:?}");
        assert_eq!(asked[0].0, entity_type::PLAYER);
        assert!(asked[0].2.contains(&(items::DIAMOND, 1)), "{asked:?}");
        drop(asked);
        let (gold, other, _) = ground(&mut h);
        assert_eq!(
            (gold, other),
            (2 + if carried == 0 { 2 } else { 0 }, 0),
            "{mode:?}"
        );
        deaf();
        h.shut_down();
    }
}

fn health_of(frame: &Frame) -> Option<f32> {
    use mc_bamboo_protocol::packet::ClientboundPacket;
    (frame.id == mc_bamboo_protocol::packet::play::SetHealth::ID)
        .then(|| f32::from_be_bytes(frame.body[..4].try_into().unwrap()))
}

fn revive(h: &mut Harness, c: &Client) {
    h.request(
        c,
        PlayRequest::ClientCommand {
            action: ClientCommandKind::PerformRespawn,
        },
    );
    for _ in 0..6 {
        h.tick();
    }
    h.confirm_teleport(c);
    h.load_player(c);
}

#[test]
fn a_refused_death_leaves_a_whole_player() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        arm(&mut h, &c, items::DIAMOND);
        let (log, order) = seen();
        hear(move |_, e| {
            let kind = match e.data {
                EventData::PlayerDying(_) => {
                    e.set_cancelled(true);
                    abi::PLAYER_DYING
                }
                EventData::PlayerDeath(_) => abi::PLAYER_DEATH,
                EventData::EntityDrops(_) => abi::ENTITY_DROPS,
                EventData::EntityDamaged(d) => {
                    log.lock().unwrap().push((0, d.dealt as i32));
                    return;
                }
                _ => return,
            };
            log.lock().unwrap().push((kind, 0));
        });
        let _ = c.take_frames();
        let dealt = act(&mut h, &c, |api, p| {
            api.damage(DataTarget::player(p), 1000.0, hit(magic()))
        });
        assert_eq!(dealt, Ok(19.0));
        for _ in 0..3 {
            h.tick();
        }
        // 206 报的是这一下打掉的，救回来的那 1 点不算。
        // 206 reports what the hit took, not counting the point given back.
        assert_eq!(*order.lock().unwrap(), [(abi::PLAYER_DYING, 0), (0, 20)]);
        let p = h.player(&c);
        assert_eq!((p.dead, p.health.health), (false, 1.0));
        assert!(p.inventory.slots.iter().any(|s| s.item == items::DIAMOND));
        // 客户端不会收到 0 血，也就不会停在死亡画面。
        // The client never hears zero health, so it does not stop at the death screen.
        let healths: Vec<f32> = c.take_frames().iter().filter_map(health_of).collect();
        assert!(!healths.contains(&0.0), "{healths:?}");
        assert_eq!(healths.last(), Some(&1.0));
        // 还能走、能再受伤。 / Still walks and still takes damage.
        let start = h.player(&c).position();
        h.move_to(&c, start.x + 0.2, start.z);
        h.tick();
        assert_ne!(h.player(&c).position().x, start.x);
        deaf();
        let killed = act(&mut h, &c, |api, p| {
            let spec = abi::DamageSpec {
                flags: abi::DAMAGE_IGNORE_COOLDOWN,
                ..hit(magic())
            };
            api.damage(DataTarget::player(p), 5.0, spec)
        });
        assert_eq!(killed, Ok(1.0));
        assert!(h.player(&c).dead);
        h.shut_down();
    }
}

#[test]
fn death_outcomes_keep_or_vanish_items_and_experience() {
    let _turn = lock();
    for mode in MODES {
        for flags in [
            0,
            abi::DEATH_KEEP_ITEMS,
            abi::DEATH_KEEP_EXPERIENCE,
            abi::DEATH_KEEP_ITEMS | abi::DEATH_KEEP_EXPERIENCE | abi::DEATH_RESPAWN_NOW,
            abi::DEATH_VANISH_ITEMS,
        ] {
            let shown = format!("{mode:?} {flags}");
            let mut h = harness(mode);
            let c = join(&mut h, "Guest");
            let killer = h.join_and_settle("Killer");
            arm(&mut h, &c, items::DIAMOND);
            h.player_region(&c)
                .players
                .get_mut(&c.id)
                .unwrap()
                .experience
                .level = 9;
            let (log, deaths) = seen();
            hear(move |api, e| {
                if let EventData::PlayerDeath(d) = e.data {
                    log.lock().unwrap().push((
                        d.attacker,
                        d.attacker_uuid,
                        api.set_death_outcome(1 << 9),
                        api.set_death_outcome(flags),
                    ));
                }
            });
            let by = handle(killer.id.0);
            act(&mut h, &c, move |api, p| {
                let spec = abi::DamageSpec {
                    attacker: by,
                    ..hit(melee())
                };
                let _ = api.damage(DataTarget::player(p), 1000.0, spec);
            });
            let (high, low) = killer.uuid.as_u64_pair();
            assert_eq!(
                *deaths.lock().unwrap(),
                [(by, abi::Uuid { high, low }, Err(Status::INVALID), Ok(()))],
                "{shown}"
            );
            for _ in 0..4 {
                h.tick();
            }
            let now = flags & abi::DEATH_RESPAWN_NOW != 0;
            assert_eq!(h.player(&c).dead, !now, "{shown}");
            if !now {
                revive(&mut h, &c);
            }
            let ground = h
                .player_region(&c)
                .entities
                .iter_public()
                .filter(|row| {
                    matches!(&row.kind, mc_bamboo_blocks::entity::KindPublic::Item { stack, .. }
                        if stack.item == items::DIAMOND)
                })
                .count();
            let p = h.player(&c);
            assert!(!p.dead, "{shown}");
            let kept = p.inventory.slots.iter().any(|s| s.item == items::DIAMOND);
            let keeps = flags & abi::DEATH_KEEP_ITEMS != 0;
            assert_eq!(kept, keeps, "{shown}");
            assert_eq!(ground, usize::from(flags & 5 == 0), "{shown}");
            assert_eq!(
                p.experience.level == 9,
                flags & abi::DEATH_KEEP_EXPERIENCE != 0,
                "{shown}"
            );
            // 只管这一次：下一次死亡照常掉。 / One death only: the next drops as usual.
            deaf();
            if keeps {
                act(&mut h, &c, |api, p| {
                    let spec = abi::DamageSpec {
                        flags: abi::DAMAGE_IGNORE_COOLDOWN,
                        ..hit(magic())
                    };
                    let _ = api.damage(DataTarget::player(p), 1000.0, spec);
                });
                for _ in 0..2 {
                    h.tick();
                }
                if h.player(&c).dead {
                    revive(&mut h, &c);
                    assert!(
                        !h.player(&c)
                            .inventory
                            .slots
                            .iter()
                            .any(|s| s.item == items::DIAMOND),
                        "{shown}"
                    );
                }
            }
            h.shut_down();
        }
    }
}

#[test]
fn riding_leads_rays_and_pushes() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let position = h.player(&c).position();
        let boat = h.player_region(&c).entities.spawn(Entity::boat(
            entity_type::OAK_BOAT,
            position.add(Vec3::new(1.0, 0.0, 0.0)),
        ));
        let pig = mob(&mut h, &c, MobType::Pig, Vec3::new(2.0, 0.0, 0.0));
        let held = c.id.0;
        h.player_region(&c).entities.with_mut(pig, |e| {
            e.with_mob(|_, m| {
                mc_bamboo_blocks::entity::mob::leash::set_leashed_to(
                    m,
                    held,
                    mc_bamboo_blocks::entity::mob::leash::LeashDelayed::Entity(*c.uuid.as_bytes()),
                );
            });
        });
        let from = at(position.add(Vec3::new(0.0, 1.5, 0.0)), DimId::Overworld);
        let mut down = from;
        down.y -= 5.0;
        let mut up = from;
        up.y += 5.0;
        let mut long = from;
        long.y += 65.0;
        use Status as S;
        let (rides, looks, rays) = act(&mut h, &c, move |api, p| {
            let me = DataTarget::player(p);
            let (boat, pig) = (handle(boat), handle(pig));
            let mut buried = from;
            buried.y -= 3.0;
            let rides = [
                api.vehicle_of(me).map(|_| ()),
                api.mount(me, Some(boat)),
                api.mount(me, Some(boat)),
                api.mount(DataTarget::entity(pig), Some(boat)),
                api.mount(DataTarget::entity(boat), Some(pig)),
                api.mount(DataTarget::player(pig), None),
            ];
            let looks = (
                api.vehicle_of(me) == Ok(boat),
                api.passengers_of(boat)
                    .map(|all| all.iter().map(|t| (t.kind, t.owner)).collect::<Vec<_>>()),
                api.leashed_by(me),
                api.is_free(me, from),
                api.is_free(me, buried),
            );
            let _ = api.mount(me, None);
            let rays = (
                api.raycast_block(from, down, 0)
                    .map(|hit| hit.map(|hit| (hit.face, hit.pos.y))),
                api.raycast_block(from, up, 0).map(|hit| hit.is_none()),
                api.raycast_block(from, long, 0).map(|_| ()),
                api.raycast_block(from, down, 1 << 6).map(|_| ()),
                api.vehicle_of(me).map(|_| ()),
                api.push(
                    me,
                    abi::Velocity {
                        x: 0.0,
                        y: 0.4,
                        z: 0.0,
                    },
                ),
                api.push(
                    me,
                    abi::Velocity {
                        x: 11.0,
                        y: 0.0,
                        z: 0.0,
                    },
                ),
                api.push(
                    DataTarget::entity(pig),
                    abi::Velocity {
                        x: 0.0,
                        y: f64::NAN,
                        z: 0.0,
                    },
                ),
            );
            (rides, looks, rays)
        });
        assert_eq!(
            rides,
            [
                Err(S::NOT_FOUND),
                Ok(()),
                Err(S::REFUSED),
                Ok(()),
                Err(S::REFUSED),
                Err(S::NOT_OWNED),
            ],
            "{mode:?}"
        );
        assert_eq!(
            looks,
            (
                true,
                Ok(vec![
                    (abi::DATA_PLAYER, handle(held)),
                    (abi::DATA_ENTITY, handle(pig))
                ]),
                Ok(vec![handle(pig)]),
                Ok(true),
                Ok(false),
            ),
            "{mode:?}"
        );
        assert!(matches!(rays.0, Ok(Some((1, _)))), "{:?}", rays.0);
        assert_eq!(rays.1, Ok(true));
        assert_eq!(
            (rays.2, rays.3, rays.4, rays.5, rays.6, rays.7),
            (
                Err(S::REFUSED),
                Err(S::INVALID),
                Err(S::NOT_FOUND),
                Ok(()),
                Err(S::INVALID),
                Err(S::INVALID)
            ),
            "{mode:?}"
        );
        h.shut_down();
    }
}

/// 一件传送的回执，等到为止。 / Wait for one teleport's receipt.
#[track_caller]
fn receipt(h: &mut Harness, tag: u64) -> (bool, u64) {
    for _ in 0..260 {
        h.tick();
        let mut all = RECEIPTS.lock().unwrap();
        if let Some(index) = all.iter().position(|r| r.0 == tag) {
            let found = all.remove(index);
            drop(all);
            // 恰好一次。 / Exactly once.
            for _ in 0..3 {
                h.tick();
            }
            assert!(RECEIPTS.lock().unwrap().iter().all(|r| r.0 != tag));
            return (found.1, found.2);
        }
    }
    panic!("teleport {tag} was never answered");
}

/// 一条船上坐着玩家和鸡，玩家还牵着猪。 / A boat with the player and a chicken; he leads a pig.
struct Family {
    boat: i32,
    chicken: i32,
    pig: i32,
}

fn family(h: &mut Harness, c: &Client) -> Family {
    let position = h.player(c).position();
    let boat = h.player_region(c).entities.spawn(Entity::boat(
        entity_type::OAK_BOAT,
        position.add(Vec3::new(1.0, 0.0, 0.0)),
    ));
    let chicken = mob(h, c, MobType::Chicken, Vec3::new(1.0, 0.0, 1.0));
    let pig = mob(h, c, MobType::Pig, Vec3::new(3.0, 0.0, 0.0));
    let holder = c.id.0;
    let uuid = *c.uuid.as_bytes();
    h.player_region(c).entities.with_mut(pig, |e| {
        e.with_mob(|_, m| {
            use mc_bamboo_blocks::entity::mob::leash::{LeashDelayed, set_leashed_to};
            set_leashed_to(m, holder, LeashDelayed::Entity(uuid));
        });
    });
    act(h, c, move |api, p| {
        api.mount(DataTarget::player(p), Some(handle(boat)))
            .and_then(|()| api.mount(DataTarget::entity(handle(chicken)), Some(handle(boat))))
    })
    .unwrap();
    Family { boat, chicken, pig }
}

impl Family {
    /// 全在 `c` 的岛上、在 `near` 旁边、骑着的还骑着、牵着的还牵着。
    /// All on `c`'s island beside `near`, still riding and still led.
    #[track_caller]
    fn check(&self, h: &mut Harness, c: &Client, near: Vec3, shown: &str) {
        let holder = c.id.0;
        assert_eq!(h.player(c).riding.vehicle, Some(self.boat), "{shown}");
        assert!(
            apart(h.player(c).position(), near) < 4.0,
            "{shown} {:?}",
            h.player(c).position()
        );
        let r = h.player_region(c);
        for uid in [self.boat, self.chicken, self.pig] {
            let row = r
                .entities
                .public_at(uid)
                .unwrap_or_else(|| panic!("{shown}: {uid} is missing"));
            assert!(
                apart(row.position, near) < 4.0,
                "{shown} {uid} {:?}",
                row.position
            );
        }
        assert_eq!(
            r.entities.public_at(self.boat).unwrap().passengers.to_vec(),
            [holder, self.chicken],
            "{shown}"
        );
        assert_eq!(
            mc_bamboo_blocks::entity::mob::leash::public_leash_holder(
                r.entities.public_at(self.pig).unwrap()
            ),
            Some(holder),
            "{shown}"
        );
    }
}

const ALL: u32 = abi::TELEPORT_VEHICLE | abi::TELEPORT_LEASHED;

#[test]
fn a_convoy_arrives_whole_or_stays_whole() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let remote = mode.map(|_| away(&mut h, "Remote"));
        let family = family(&mut h, &c);
        let home = h.player(&c).position();
        let y = GROUND;
        family.check(&mut h, &c, home, "start");
        let over = DimId::Overworld;
        // 近处、远处（多岛时在别的岛上，或者还没加载）、下界、再回来。
        // Near, far (another island or unloaded), the nether, and back.
        let stops = [
            ("near", over, Vec3::new(12.5, y, 4.5)),
            ("far", over, Vec3::new(412.5, y, 12.5)),
            ("unloaded", over, Vec3::new(-700.5, y, 300.5)),
            ("nether", DimId::Nether, Vec3::new(24.5, 100.0, 24.5)),
            ("back", over, Vec3::new(8.5, y, 8.5)),
        ];
        for (tag, (name, dim, to)) in stops.into_iter().enumerate() {
            let shown = format!("{mode:?} {name}");
            let (log, asked) = seen();
            // 先被否决一次：谁都不动。 / A veto first: nobody moves.
            hear(move |_, e| {
                if let EventData::PlayerTeleport(t) = e.data {
                    log.lock().unwrap().push(t.cause);
                    e.set_cancelled(true);
                }
            });
            let before = h.player(&c).position();
            let from = h.player(&c).dim;
            let tag = tag as u64 * 2 + 1;
            let go = move |api: Api, p: u64, tag| {
                api.teleport(DataTarget::player(p), at(to, dim), 77.0, 5.0, ALL, tag)
            };
            act(&mut h, &c, move |api, p| go(api, p, tag)).unwrap();
            assert_eq!(
                receipt(&mut h, tag),
                (false, abi::RETIRED_REFUSED.into()),
                "{shown}"
            );
            assert_eq!(
                std::mem::take(&mut *asked.lock().unwrap()),
                [abi::TELEPORT_BY_PLUGIN],
                "{shown}"
            );
            assert_eq!(h.player(&c).dim, from, "{shown}");
            family.check(&mut h, &c, before, &format!("{shown} vetoed"));

            deaf();
            act(&mut h, &c, move |api, p| go(api, p, tag + 1)).unwrap();
            assert_eq!(receipt(&mut h, tag + 1), (true, handle(c.id.0)), "{shown}");
            assert_eq!(h.player(&c).dim, dim, "{shown}");
            family.check(&mut h, &c, to, &shown);
            assert!(
                (h.player(&c).yaw - 77.0).abs() < 0.01,
                "{shown} {}",
                h.player(&c).yaw
            );
            h.confirm_teleport(&c);
            // 之后几刻不会散。 / It does not fall apart later.
            for _ in 0..12 {
                h.tick();
            }
            family.check(&mut h, &c, to, &format!("{shown} later"));
        }
        // 原来的地方没有剩下的，也没有重复。 / Nothing stays behind and nothing is doubled.
        let mut copies = 0;
        for island in h.world.islands.parked() {
            copies += island
                .region
                .entities
                .iter_public()
                .filter(|row| [family.boat, family.chicken, family.pig].contains(&row.uid))
                .count();
        }
        assert_eq!(copies, 3, "{mode:?}");
        drop(remote);
        h.shut_down();
    }
}

#[test]
fn teleport_flags_receipts_and_refusals() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let Family { boat, chicken, pig } = family(&mut h, &c);
        let y = GROUND;
        let over = DimId::Overworld;
        let me = DataTarget::player(handle(c.id.0));
        let near = at(Vec3::new(12.5, y, 4.5), over);
        let bad = act(&mut h, &c, move |api, p| {
            let me = DataTarget::player(p);
            [
                api.teleport(me, near, 0.0, 0.0, 8, 1),
                api.teleport(me, near, f32::NAN, 0.0, 0, 1),
                api.teleport(
                    me,
                    abi::Location {
                        x: f64::NAN,
                        ..near
                    },
                    0.0,
                    0.0,
                    0,
                    1,
                ),
                api.teleport(me, abi::Location { x: 4e7, ..near }, 0.0, 0.0, 0, 1),
                api.teleport(
                    me,
                    abi::Location {
                        dimension: 9,
                        ..near
                    },
                    0.0,
                    0.0,
                    0,
                    1,
                ),
                api.teleport(DataTarget::entity(1 << 30), near, 0.0, 0.0, 0, 1),
            ]
        });
        use Status as S;
        assert_eq!(
            bad,
            [
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::INVALID),
                Err(S::NOT_OWNED)
            ],
            "{mode:?}"
        );

        // 什么都不带：人下来走，船和鸡留下。 / Nothing along: he gets off, boat and chicken stay.
        act(&mut h, &c, move |api, _| {
            api.teleport(me, near, 0.0, 0.0, 0, 2)
        })
        .unwrap();
        assert_eq!(receipt(&mut h, 2), (true, handle(c.id.0)), "{mode:?}");
        h.confirm_teleport(&c);
        assert_eq!(h.player(&c).riding.vehicle, None);
        assert_eq!(h.player(&c).position().x, 12.5);
        let r = h.player_region(&c);
        let left = r.entities.public_at(boat).unwrap();
        assert!((left.position.x - near.x).abs() > 2.0);
        assert_eq!(left.passengers.to_vec(), [chicken]);

        // 实体自己走，骑在上面的跟着；回执落在它的岛上，没有玩家句柄。
        // An entity by itself brings its riders; the receipt runs on its island.
        act(&mut h, &c, move |api, _| {
            api.teleport(DataTarget::entity(handle(boat)), near, 10.0, 0.0, 0, 3)
        })
        .unwrap();
        assert!(receipt(&mut h, 3).0, "{mode:?}");
        let r = h.player_region(&c);
        for uid in [boat, chicken] {
            assert!((r.entities.public_at(uid).unwrap().position.x - near.x).abs() < 2.0);
        }

        // 同一个人连着传两次，前一件作废。 / A second request for the same body voids the first.
        act(&mut h, &c, move |api, _| {
            api.teleport(me, at(Vec3::new(20.5, y, 8.5), over), 0.0, 0.0, 0, 4)?;
            api.teleport(me, at(Vec3::new(8.5, y, 8.5), over), 0.0, 0.0, 0, 5)
        })
        .unwrap();
        assert!(receipt(&mut h, 5).0, "{mode:?}");
        assert_eq!(
            std::mem::take(&mut *RECEIPTS.lock().unwrap()),
            [(4, false, abi::RETIRED_REPLACED.into())]
        );
        assert_eq!(h.player(&c).position().x, 8.5);
        h.confirm_teleport(&c);

        // 安全落点：在实心里就挪到最近能站的，四周都没有就整件取消。
        // Safe landing: from inside solid ground to the nearest standable cell; with none
        // around, the whole thing is called off.
        let buried = at(Vec3::new(8.5, y - 2.0, 20.5), over);
        act(&mut h, &c, move |api, _| {
            api.teleport(me, buried, 0.0, 0.0, abi::TELEPORT_SAFE, 6)
        })
        .unwrap();
        assert!(receipt(&mut h, 6).0, "{mode:?}");
        assert_eq!(h.player(&c).position(), Vec3::new(8.5, y, 20.5), "{mode:?}");
        h.confirm_teleport(&c);
        let sky = at(Vec3::new(8.5, y + 100.0, 20.5), over);
        act(&mut h, &c, move |api, _| {
            api.teleport(me, sky, 0.0, 0.0, abi::TELEPORT_SAFE, 7)
        })
        .unwrap();
        let refused = (false, u64::from(abi::RETIRED_REFUSED));
        assert_eq!(receipt(&mut h, 7), refused, "{mode:?}");
        assert_eq!(h.player(&c).position(), Vec3::new(8.5, y, 20.5));

        // 落地前实体没了，或者人死了：退役一次。 / Gone or dead before landing: retired once.
        act(&mut h, &c, move |api, _| {
            let far = at(Vec3::new(-900.5, y, 8.5), over);
            api.teleport(DataTarget::entity(handle(pig)), far, 0.0, 0.0, 0, 8)?;
            api.remove_entity(handle(pig))?;
            api.teleport(me, far, 0.0, 0.0, 0, 9)?;
            api.damage(me, 1000.0, hit(magic())).map(|_| ())
        })
        .unwrap();
        let gone = (false, u64::from(abi::RETIRED_GONE));
        assert_eq!(receipt(&mut h, 8), gone, "{mode:?}");
        h.tick();
        assert!(h.player(&c).dead);
        let late = std::mem::take(&mut *RECEIPTS.lock().unwrap());
        if late.is_empty() {
            assert_eq!(receipt(&mut h, 9), refused);
        } else {
            assert_eq!(late, [(9, refused.0, refused.1)]);
        }
        h.shut_down();
    }
}

/// 只告诉在那个实体上存过数据的插件；新生成的不算。
/// Only plugins with data on the entity hear it; freshly spawned ones do not count.
#[test]
fn loaded_entities_are_announced_to_the_plugin_that_marked_them() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let (log, loaded) = seen();
        hear(move |api, e| {
            if let EventData::EntityLoaded(l) = e.data {
                let data = api.entity_data(l.subject.entity).is_ok();
                log.lock().unwrap().push((l.subject.entity, data));
            }
        });
        let at = h.player(&c).position().add(Vec3::new(2.0, 0.0, 0.0));
        let r = h.player_region(&c);
        let mut mark = |keys: &[&str]| {
            let uid = r.entities.spawn(Entity::by_mob_type(MobType::Pig, at));
            let data = r.entities.persistent_data_mut();
            for key in keys {
                data.entry(uid)
                    .or_default()
                    .push(((*key).to_owned(), mc_bamboo_nbt::Tag::Int(1)));
            }
            uid
        };
        let mine = mark(&["script:tag"]);
        let other = mark(&["scripted:tag"]);
        let both = mark(&["zoo:tag", "script:a"]);
        let none = mark(&[]);
        h.tick();
        assert!(loaded.lock().unwrap().is_empty(), "{mode:?}");
        // 装作这个区块刚读进来。 / As if this chunk had just been read in.
        let r = h.player_region(&c);
        crate::plugin::entities::note_loaded(r, ChunkPos::containing(at.x, at.z));
        for _ in 0..3 {
            h.tick();
        }
        let mut heard = std::mem::take(&mut *loaded.lock().unwrap());
        heard.sort_unstable();
        assert_eq!(
            heard,
            [(handle(mine), true), (handle(both), true)],
            "{mode:?} {other} {none}"
        );
        deaf();
        h.shut_down();
    }
}

/// 死了没重生就下线，再进来重生，留下的东西还在，而且只还一次。
/// Leaving dead and respawning after coming back still returns what was kept, once.
#[test]
fn a_death_outcome_survives_leaving_before_respawn() {
    let _turn = lock();
    let mut h = harness(None);
    let c = join(&mut h, "Guest");
    arm(&mut h, &c, items::DIAMOND);
    hear(|api, e| {
        if let EventData::PlayerDeath(_) = e.data {
            api.set_death_outcome(abi::DEATH_KEEP_ITEMS).unwrap();
        }
    });
    act(&mut h, &c, |api, p| {
        let _ = api.damage(DataTarget::player(p), 1000.0, hit(magic()));
    });
    h.tick();
    assert!(h.player(&c).dead);
    let saved = crate::player_save::runtime_player_data(h.player(&c))
        .to_gzip()
        .unwrap();
    h.leave(&c);
    for _ in 0..3 {
        h.tick();
    }
    deaf();
    let again = h.join_uuid_with_data("Guest", c.uuid, Some(saved));
    for _ in 0..3 {
        h.tick();
    }
    assert!(h.player(&again).health.health <= 0.0);
    revive(&mut h, &again);
    let p = h.player(&again);
    assert!(!p.dead && p.health.health > 0.0);
    assert!(p.inventory.slots.iter().any(|s| s.item == items::DIAMOND));
    let again = crate::player_save::runtime_player_data(p);
    assert!(!format!("{again:?}").contains("BambooDeathOutcome"));
    h.shut_down();
}

/// 图腾先救，救下来就不问 211；`/kill` 那种穿透无敌的不看图腾，照问。
/// A totem saves first and then 211 is not asked; `/kill` ignores totems and still asks.
#[test]
fn a_totem_comes_before_the_question_and_kill_still_asks() {
    let _turn = lock();
    let mut h = harness(None);
    let c = join(&mut h, "Guest");
    let (log, asked) = seen();
    hear(move |_, e| {
        if let EventData::PlayerDying(d) = e.data {
            log.lock().unwrap().push(d.damage_type);
            e.set_cancelled(true);
        }
    });
    for (kind, used) in [("minecraft:magic", true), ("minecraft:generic_kill", false)] {
        arm(&mut h, &c, items::TOTEM_OF_UNDYING);
        let kind = mc_bamboo_blocks::entity::mob::DamageKind::from_key(kind)
            .and_then(|kind| kind.registry_id())
            .unwrap();
        act(&mut h, &c, move |api, p| {
            let spec = abi::DamageSpec {
                flags: abi::DAMAGE_IGNORE_COOLDOWN,
                ..hit(kind)
            };
            api.damage(DataTarget::player(p), 1000.0, spec).unwrap();
        });
        let p = h.player(&c);
        // 图腾带的再生可能已经回了一点。 / The totem's regeneration may have healed a point.
        assert!(!p.dead && (1.0..=2.0).contains(&p.health.health));
        let held = p
            .inventory
            .slots
            .iter()
            .any(|s| s.item == items::TOTEM_OF_UNDYING);
        assert_eq!(held, !used);
        assert_eq!(
            std::mem::take(&mut *asked.lock().unwrap()),
            if used { vec![] } else { vec![kind] }
        );
    }
    deaf();
    h.shut_down();
}

/// 211 一直不让死：连着几下、虚空、`/kill` 都留 1 点血，效果、火、坐骑、经验和统计都不动。
/// With 211 refusing every time, repeated hits, the void and `/kill` leave one health point and
/// the effects, fire, mount, experience and statistics as they were.
#[test]
fn refused_deaths_leave_effects_mount_and_statistics_alone() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let family = family(&mut h, &c);
        let p = h.player_region(&c).players.get_mut(&c.id).unwrap();
        p.experience.level = 7;
        let speed = mc_bamboo_data::registries::mob_effect::SPEED;
        act(&mut h, &c, move |api, p| {
            api.add_effect(
                p,
                abi::MobEffect {
                    id: speed,
                    duration: 6000,
                    ..Default::default()
                },
            )
        })
        .unwrap();
        let deaths = |h: &mut Harness| {
            format!("{:?}", h.player(&c).item_use_stats)
                .matches("DEATHS")
                .count()
        };
        let before = deaths(&mut h);
        let (log, asked) = seen();
        hear(move |_, e| match e.data {
            EventData::PlayerDying(d) => {
                log.lock().unwrap().push(d.damage_type);
                e.set_cancelled(true);
            }
            EventData::PlayerDeath(_) | EventData::EntityDrops(_) => log.lock().unwrap().push(-1),
            _ => {}
        });
        let id = |name| {
            mc_bamboo_blocks::entity::mob::DamageKind::from_key(name)
                .and_then(|kind| kind.registry_id())
                .unwrap()
        };
        let kinds = [
            magic(),
            magic(),
            id("minecraft:out_of_world"),
            id("minecraft:generic_kill"),
            id("minecraft:in_fire"),
        ];
        let _ = c.take_frames();
        act(&mut h, &c, move |api, p| {
            for kind in kinds {
                let spec = abi::DamageSpec {
                    flags: abi::DAMAGE_IGNORE_COOLDOWN,
                    ..hit(kind)
                };
                api.damage(DataTarget::player(p), 1000.0, spec).unwrap();
            }
        });
        h.request(&c, PlayRequest::unsigned_command("kill @s"));
        for _ in 0..3 {
            h.tick();
        }
        let heard = std::mem::take(&mut *asked.lock().unwrap());
        assert!(heard.starts_with(&kinds), "{mode:?} {heard:?}");
        assert!(!heard.contains(&-1), "{mode:?} {heard:?}");
        let healths: Vec<f32> = c.take_frames().iter().filter_map(health_of).collect();
        assert!(!healths.contains(&0.0), "{mode:?} {healths:?}");
        assert_eq!(deaths(&mut h), before);
        let p = h.player(&c);
        assert_eq!((p.dead, p.health.health), (false, 1.0), "{mode:?}");
        assert!(!p.awaiting_respawn && p.effects.has(speed));
        assert_eq!(p.experience.level, 7);
        assert_eq!(p.riding.vehicle, Some(family.boat));
        deaf();
        h.shut_down();
    }
}

/// 站在传送门里等下界加载时被插件传走，等门那一趟作废，不会过一会儿又被拉进下界。
/// Teleported by a plugin while a portal trip waits for the nether, the trip is void and does
/// not pull the player in later.
#[test]
fn a_teleport_voids_a_waiting_portal_trip() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let to = Vec3::new(12.5, GROUND, 4.5);
        *ACT.lock().unwrap() = Some(Box::new(move |api, p| {
            api.teleport(
                DataTarget::player(p),
                at(to, DimId::Overworld),
                0.0,
                0.0,
                0,
                1,
            )
            .unwrap();
        }));
        h.request(&c, PlayRequest::unsigned_command("act"));
        h.world.master.request_player_transit(
            c.id,
            DimId::Nether,
            crate::dimension_change::TransitTarget::NetherPortal {
                pos: mc_bamboo_core::BlockPos::new(900, 70, 900),
                axis: mc_bamboo_core::Axis::X,
                relative: Vec3::default(),
            },
            false,
        );
        assert!(receipt(&mut h, 1).0, "{mode:?}");
        for _ in 0..80 {
            h.tick();
        }
        assert_eq!(h.player(&c).dim, DimId::Overworld, "{mode:?}");
        assert!(apart(h.player(&c).position(), to) < 1.0, "{mode:?}");
        h.shut_down();
    }
}

/// 不在自己那一刻里被打死的生物，146 报的也是它自己的种类。
/// A mob killed outside its own tick is still reported by its own type in 146.
#[test]
fn dropped_items_name_the_mob_that_was_hit() {
    let _turn = lock();
    for mode in MODES {
        let mut h = harness(mode);
        let c = join(&mut h, "Guest");
        let pig = mob(&mut h, &c, MobType::Pig, Vec3::new(3.0, 0.0, 0.0));
        let (log, heard) = seen();
        hear(move |_, e| {
            if let EventData::EntityDropItem(d) = e.data {
                log.lock()
                    .unwrap()
                    .push((d.subject.entity, d.subject.entity_type));
            }
        });
        act(&mut h, &c, move |api, _| {
            api.damage(DataTarget::entity(handle(pig)), 100.0, hit(magic()))
        })
        .unwrap();
        let heard = std::mem::take(&mut *heard.lock().unwrap());
        assert!(!heard.is_empty());
        assert!(
            heard.iter().all(|&e| e == (handle(pig), entity_type::PIG)),
            "{mode:?} {heard:?}"
        );
        deaf();
        h.shut_down();
    }
}

/// 每种实体的数据随机改坏再生成、再合并：只会被拒或被忽略，不会崩，也写得回去。
/// Every entity type's data, broken at random, then spawned and merged: refused or ignored, never
/// a crash, and still writable.
#[test]
fn broken_entity_data_never_crashes() {
    fn next(state: &mut u64) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 8) as usize
    }
    fn junk(state: &mut u64) -> Tag {
        let item = |count: i32, components: Tag| {
            compound([
                ("id", Tag::String("minecraft:diamond_sword".into())),
                ("count", Tag::Int(count)),
                ("components", components),
            ])
        };
        match next(state) % 16 {
            // 再大只会碰到调试构建的溢出检查，发行版和 Java 一样绕回去。
            // Anything larger only trips the overflow checks of debug builds; releases wrap as Java.
            0 => Tag::Int(-1_000_000_007),
            1 => Tag::Int(1_000_000_007),
            2 => Tag::Byte(-100),
            3 => Tag::Double(1e9),
            4 => Tag::Float(-1e9),
            5 => Tag::String(String::new()),
            6 => Tag::String("minecraft:nowhere".into()),
            7 => Tag::List(vec![]),
            8 => Tag::List(vec![Tag::Int(1), Tag::Int(-1)]),
            9 => Tag::IntArray(vec![1]),
            10 => Tag::Long(i64::MIN / 4),
            11 => compound([]),
            12 => item(-5, compound([])),
            13 => item(
                99,
                compound([
                    ("minecraft:max_stack_size", Tag::Int(-1)),
                    ("minecraft:enchantments", Tag::Int(3)),
                    ("minecraft:nowhere", compound([])),
                ]),
            ),
            14 => Tag::List(vec![item(i32::MAX, Tag::Int(0)); 3]),
            _ => Tag::Short(-32_000),
        }
    }
    fn spoil(tag: &mut Tag, state: &mut u64) {
        match tag {
            Tag::Compound(fields) if !fields.is_empty() => {
                let at = next(state) % fields.len();
                match next(state) % 4 {
                    0 => fields[at].1 = junk(state),
                    1 => {
                        fields.remove(at);
                    }
                    2 => fields.push((fields[at].0.clone(), junk(state))),
                    _ => spoil(&mut fields[at].1, state),
                }
            }
            Tag::List(list) if !list.is_empty() => {
                let at = next(state) % list.len();
                if next(state).is_multiple_of(2) {
                    list[at] = junk(state);
                } else {
                    spoil(&mut list[at], state);
                }
            }
            other => *other = junk(state),
        }
    }

    let _turn = lock();
    let mut h = harness(None);
    let c = join(&mut h, "Guest");
    h.player_region(&c)
        .players
        .get_mut(&c.id)
        .unwrap()
        .game_mode = mc_bamboo_protocol::packet::play::GameMode::Creative;
    let here = at(
        h.player(&c).position().add(Vec3::new(5.0, 1.0, 5.0)),
        DimId::Overworld,
    );
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut made = 0;
    let kinds: Vec<i32> = (0..)
        .take_while(|&k| mc_bamboo_data::registries::entity_type::name_of(k).is_some())
        .collect();
    // 一条命令试一批，命令发得太勤会被踢。 / A batch per command; too many commands get kicked.
    for batch in kinds.chunks(16) {
        let batch = batch.to_vec();
        let mut state = next(&mut state) as u64 | 1;
        let (wrong, ids) = act(&mut h, &c, move |api, _| {
            let (mut wrong, mut ids) = (Vec::new(), Vec::new());
            for kind in batch {
                let empty = compound([]);
                let Ok(plain) = api.spawn_entity_data(kind, here, 0.0, 0.0, &empty) else {
                    continue;
                };
                ids.push(plain);
                let data = match api.entity_data(plain) {
                    Ok(data) => data,
                    Err(status) => {
                        wrong.push(format!("{kind} {status:?}"));
                        continue;
                    }
                };
                for round in 0..24 {
                    let mut bad = data.clone();
                    let Tag::Compound(fields) = &mut bad else {
                        unreachable!()
                    };
                    fields.retain(|(key, _)| key != "UUID");
                    if round % 4 == 0 {
                        let rider =
                            ["minecraft:player", "minecraft:pig", "", "nope"][round / 4 % 4];
                        let rider = compound([("id", Tag::String(rider.into()))]);
                        let riders = vec![rider, junk(&mut state)];
                        fields.push(("Passengers".into(), Tag::List(riders)));
                    }
                    for _ in 0..=next(&mut state) % 4 {
                        spoil(&mut bad, &mut state);
                    }
                    if let Ok(id) = api.spawn_entity_data(kind, here, 0.0, 0.0, &bad) {
                        // 读得出来，也就存得进盘。 / Readable, hence savable.
                        if let Err(status) = api.entity_data(id) {
                            wrong.push(format!("{kind} {status:?} {bad:?}"));
                        }
                        ids.push(id);
                    }
                    let mut patch = data.clone();
                    spoil(&mut patch, &mut state);
                    if let Tag::Compound(fields) = &mut patch {
                        fields.retain(|(key, _)| !["UUID", "Pos", "id"].contains(&key.as_str()));
                    }
                    let _ = api.merge_entity_data(plain, &patch);
                    if api.entity_subject(plain).is_ok()
                        && let Err(status) = api.entity_data(plain)
                    {
                        wrong.push(format!("{kind} {status:?} {patch:?}"));
                    }
                }
            }
            (wrong, ids)
        });
        assert!(wrong.is_empty(), "{wrong:#?}");
        made += ids.len();
        h.tick();
        h.tick();
        let r = h.player_region(&c);
        for id in ids {
            r.entities.remove(uid_of(id));
        }
        let left: Vec<_> = r.entities.iter_public().map(|row| row.uid).collect();
        for uid in left {
            r.entities.remove(uid);
        }
    }
    assert!(made > 1000, "{made}");
    h.shut_down();
}
