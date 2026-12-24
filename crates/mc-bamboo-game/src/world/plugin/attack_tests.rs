//! 打人和点人：攻击者是玩家时 UUID 一定有，点玩家和点生物一样派发。
//! Hits and clicks: a player behind a hit always has a UUID, and clicking a player is reported
//! the way clicking a mob is.

use super::super::tests::{Client, Harness};
use super::*;
use bamboo_plugin::{Api, Event, EventData, Plugin, Registrar, Status, abi};
use mc_bamboo_blocks::entity::{
    Entity,
    arrow::{ArrowShot, Pickup},
    end_crystal,
    minecart::MinecartKind,
    mob::{MobType, tame},
    splash_potion::SplashShot,
};
use mc_bamboo_core::{BlockPos, Direction, Hand, Vec3};
use mc_bamboo_data::{
    items,
    registries::{data_component_type, entity_type, potion},
};
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, PatchEntry},
    item::ItemStack,
    packet::play::{GameMode, PlayerActionKind},
};
use std::sync::{
    Mutex, PoisonError,
    atomic::{AtomicU64, Ordering::Relaxed},
};

/// 插件看到的一件事。 / One thing the plugin saw.
#[derive(Clone, Copy, Debug)]
enum Seen {
    Click(abi::UseEntity),
    Attack(abi::PlayerAttackEntity),
    /// 挨打的句柄、伤害来源，和事件自己带的 UUID。
    /// The victim's handle, the damage source and the UUID carried by the event itself.
    Hurt(u64, abi::DamageInfo, abi::Uuid),
}

static SEEN: Mutex<Vec<Seen>> = Mutex::new(Vec::new());
/// 打这个句柄的那一下被取消。 / Attacks on this handle are cancelled.
static SPARED: AtomicU64 = AtomicU64::new(0);
/// 静态插件同一时刻只能装一份。 / A static plugin loads once at a time.
static TURN: Mutex<()> = Mutex::new(());

struct Referee(Api);

impl Plugin for Referee {
    fn on_load(reg: &Registrar) -> Result<Self, Status> {
        for kind in [
            abi::USE_ENTITY,
            abi::PLAYER_ATTACK_ENTITY,
            abi::PLAYER_HURT,
            abi::ENTITY_HURT,
        ] {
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
    fn on_event(&self, event: &mut Event<'_>, _: u64) -> Result<(), Status> {
        let seen = match event.data {
            EventData::UseEntity(e) => Seen::Click(e),
            EventData::PlayerAttackEntity(e) => {
                event.set_cancelled(e.subject.entity == SPARED.load(Relaxed));
                Seen::Attack(e)
            }
            EventData::PlayerHurt(e) => {
                let source = self.0.damage_source()?;
                Seen::Hurt(e.player, source, source.attacker_uuid)
            }
            EventData::EntityHurt(e) => {
                Seen::Hurt(e.subject.entity, self.0.damage_source()?, e.attacker_uuid)
            }
            _ => return Ok(()),
        };
        SEEN.lock().unwrap().push(seen);
        Ok(())
    }
}
bamboo_plugin::export_plugin!(Referee, static_when = test);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Sword,
    Sweep,
    Stab,
    Charge,
    Arrow,
    Potion,
    Wolf,
}

const WAYS: [Way; 7] = [
    Way::Sword,
    Way::Sweep,
    Way::Stab,
    Way::Charge,
    Way::Arrow,
    Way::Potion,
    Way::Wolf,
];

struct Arena {
    h: Harness,
    alice: Client,
    bob: Client,
    /// 爱丽丝站的地方。 / Where Alice stands.
    at: Vec3,
}

impl Arena {
    fn new(threads: usize) -> Self {
        let mut h = Harness::new_islands(2, threads);
        super::install_fixture(&mut h, bamboo_plugin_v1);
        let alice = h.join_and_settle("Alice");
        let bob = h.join_and_settle("Bob");
        // 近战目标要先等 20 刻。 / A melee goal first waits 20 ticks.
        for _ in 0..21 {
            h.tick();
        }
        let at = h.player(&alice).position();
        Self { h, alice, bob, at }
    }

    /// 爱丽丝朝东站好、满充能拿着 `held`；鲍勃在东边 `apart` 格，满血、能挨打。
    /// Alice faces east, fully charged and holding `held`; Bob stands `apart` blocks east of
    /// her with full health and no invulnerability.
    fn face_off(&mut self, held: i32, apart: f64) {
        let region = self.h.player_region(&self.alice);
        for (id, offset, item) in [(self.alice.id, 0.0, held), (self.bob.id, apart, items::AIR)] {
            let player = region.players.get_mut(&id).unwrap();
            player.set_position(
                &mut region.player_grid,
                self.at.add(Vec3::new(offset, 0.0, 0.0)),
            );
            (player.yaw, player.pitch) = (-90.0, 0.0);
            player.game_mode = GameMode::Survival;
            player.on_ground = true;
            player.motion.known_movement = Vec3::default();
            player.health.health = 20.0;
            player.health.invulnerable_time = 0;
            player.health.damage_cooldown = 0;
            let slot = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[slot] = if item == items::AIR {
                ItemStack::empty()
            } else {
                ItemStack::new(item, 1)
            };
            player.last_main_hand_item = player.inventory.slots[slot].clone();
            crate::player_attributes::rebuild_player(player, false);
            player.attack_strength_ticker = 100;
        }
        SEEN.lock().unwrap().clear();
    }

    /// 东边 `apart` 格站一个不动的村民（和玩家差不多高，平视的长矛刺得到）。
    /// A still villager `apart` blocks east, tall enough for a level spear.
    fn villager(&mut self, apart: f64) -> i32 {
        let at = self.at.add(Vec3::new(apart, 0.0, 0.0));
        let mut villager = Entity::by_mob_type(MobType::Villager, at);
        villager.with_mob(|_, mob| mob.no_ai = true);
        self.h.player_region(&self.alice).entities.spawn(villager)
    }

    fn click(&mut self, request: PlayRequest) -> Vec<Seen> {
        self.h.request(&self.alice, request);
        self.h.tick();
        std::mem::take(&mut *SEEN.lock().unwrap())
    }

    /// 用 `way` 打 `victim`（在东边 `apart` 格），返回它挨打时的伤害来源。
    /// Hit `victim`, `apart` blocks to the east, the given `way`; returns the source of the hit.
    fn hit(&mut self, way: Way, victim: i32, apart: f64) -> (abi::DamageInfo, abi::Uuid) {
        let (alice, uuid) = (self.alice.id, *self.alice.uuid.as_bytes());
        let east = Vec3::new(1.0, 0.0, 0.0);
        let eye = self.at.add(Vec3::new(0.4, 1.0, 0.0));
        match way {
            Way::Sword => self
                .h
                .request(&self.alice, PlayRequest::Attack { entity_id: victim }),
            Way::Sweep => {
                let beside = self.villager(apart - 0.6);
                self.h
                    .request(&self.alice, PlayRequest::Attack { entity_id: beside });
            }
            Way::Stab => self.h.request(
                &self.alice,
                PlayRequest::PlayerAction {
                    action: PlayerActionKind::Stab,
                    pos: BlockPos::new(0, 0, 0),
                    face: Direction::Down,
                    sequence: 0,
                },
            ),
            Way::Charge => {
                let region = self.h.player_region(&self.alice);
                let player = region.players.get_mut(&alice).unwrap();
                player.motion.known_movement = Vec3::new(0.5, 0.0, 0.0);
                crate::player_attack::kinetic_tick(region, alice, 32);
            }
            Way::Arrow => {
                let region = self.h.player_region(&self.alice);
                let (mut level, ticks) = region.block_level();
                mc_bamboo_blocks::World::new(&mut level, ticks).spawn_arrow_shot(ArrowShot {
                    position: eye,
                    direction: east,
                    power: 3.0,
                    uncertainty: 0.0,
                    source_movement: None,
                    owner: Some(alice.0),
                    owner_uuid: Some(uuid),
                    ammo: ItemStack::new(items::ARROW, 1),
                    weapon: None,
                    critical: false,
                    pickup: Pickup::Disallowed,
                });
            }
            Way::Potion => {
                let mut patch = ComponentPatch::new();
                patch.put(
                    data_component_type::POTION_CONTENTS,
                    PatchEntry::Set(ComponentValue::PotionContents {
                        potion: Some(potion::HARMING),
                        custom_color: None,
                        custom_effects: Vec::new(),
                        custom_name: None,
                    }),
                );
                let (added, removed) = patch.to_opaque();
                let mut item = ItemStack::new(items::SPLASH_POTION, 1);
                (item.added, item.removed) = (added, removed);
                let region = self.h.player_region(&self.alice);
                let (mut level, ticks) = region.block_level();
                mc_bamboo_blocks::World::new(&mut level, ticks).spawn_splash_shot(&SplashShot {
                    position: eye,
                    direction: east,
                    power: 1.0,
                    uncertainty: 0.0,
                    source_movement: None,
                    owner: Some(alice.0),
                    owner_uuid: Some(uuid),
                    item,
                });
            }
            Way::Wolf => {
                let mut wolf = Entity::by_mob_type(
                    MobType::Wolf,
                    self.at.add(Vec3::new(apart + 0.8, 0.0, 0.0)),
                );
                wolf.on_ground = true;
                wolf.with_mob(|_, mob| {
                    tame::set_tame(mob, true, false);
                    mob.tame.owner = Some(uuid);
                    mob.target = Some(victim);
                });
                self.h.player_region(&self.alice).entities.spawn(wolf);
            }
        }
        let handle = crate::plugin::handle(crate::inbound::PlayerId(victim));
        for _ in 0..40 {
            if let Some(found) = SEEN.lock().unwrap().iter().find_map(|seen| match seen {
                Seen::Hurt(hurt, source, uuid) if *hurt == handle => Some((*source, *uuid)),
                _ => None,
            }) {
                return found;
            }
            self.h.tick();
        }
        panic!("{way:?} 没打中 / never hit: {:?}", SEEN.lock().unwrap());
    }

    fn clear_entities(&mut self) {
        let region = self.h.player_region(&self.alice);
        for uid in region.entities.ids() {
            region.entities.remove(uid);
        }
    }
}

/// 剑、横扫、长矛、箭、药水、宠物，对玩家和对生物：攻击者是玩家时事件和 `damage_source`
/// 都带着他的 UUID，宠物咬人时带的是宠物自己的。
///
/// Sword, sweep, spear, arrow, potion and pet, against a player and a mob: a player attacker
/// always comes with a UUID in both the event and `damage_source`, and a pet with its own.
#[test]
fn a_player_behind_any_hit_comes_with_a_uuid() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    SPARED.store(0, Relaxed);
    for threads in [0, 2] {
        let mut arena = Arena::new(threads);
        let (high, low) = arena.alice.uuid.as_u64_pair();
        let alice = crate::plugin::handle(arena.alice.id);
        for mob in [false, true] {
            for way in WAYS {
                let (held, apart) = match way {
                    Way::Stab | Way::Charge => (items::IRON_SPEAR, 2.0),
                    Way::Sword | Way::Sweep => (items::IRON_SWORD, 2.5),
                    _ => (items::AIR, 2.5),
                };
                // 打生物时鲍勃站远一点，免得替它挨打。
                // Against a mob Bob steps aside so that he does not take the hit.
                arena.face_off(held, if mob { -6.0 } else { apart });
                let victim = if mob {
                    arena.villager(apart)
                } else {
                    arena.bob.id.0
                };
                let (source, uuid) = arena.hit(way, victim, apart);
                let case = format!("threads {threads}, mob {mob}, {way:?}: {source:?}");
                assert_eq!(uuid, source.attacker_uuid, "{case}");
                if way == Way::Wolf {
                    assert_eq!(source.attacker_is_player, 0, "{case}");
                    assert_ne!(uuid, abi::Uuid::default(), "{case}");
                    assert_ne!(uuid, abi::Uuid { high, low }, "{case}");
                } else {
                    assert_eq!(source.attacker_is_player, 1, "{case}");
                    assert_eq!(source.attacker, alice, "{case}");
                    assert_eq!(uuid, abi::Uuid { high, low }, "{case}");
                    let ranged = matches!(way, Way::Arrow | Way::Potion);
                    assert_eq!(source.direct != alice, ranged, "{case}");
                }
                arena.clear_entities();
            }
        }
        arena.h.shut_down();
    }
}

/// 打船、矿车和末影水晶也带着；水晶炸到人时，来源还是打它的玩家。
/// So do hits on boats, minecarts and end crystals, and the crystal's blast still names the
/// player who hit it.
#[test]
fn hitting_a_thing_comes_with_a_uuid_too() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    SPARED.store(0, Relaxed);
    for threads in [0, 2] {
        let mut arena = Arena::new(threads);
        let (high, low) = arena.alice.uuid.as_u64_pair();
        let there = arena.at.add(Vec3::new(2.0, 0.0, 0.0));
        for thing in [
            Entity::boat(entity_type::OAK_BOAT, there),
            Entity::minecart(MinecartKind::Rideable, there),
            end_crystal::entity(there),
        ] {
            arena.face_off(items::AIR, -4.0);
            let blast = thing.kind.entity_type() == entity_type::END_CRYSTAL;
            let uid = arena.h.player_region(&arena.alice).entities.spawn(thing);
            let seen = arena.click(PlayRequest::Attack { entity_id: uid });
            let mut victims = Vec::new();
            for seen in &seen {
                if let Seen::Hurt(victim, source, uuid) = seen {
                    assert_eq!(source.attacker_is_player, 1, "{source:?}");
                    assert_eq!(*uuid, abi::Uuid { high, low }, "{source:?}");
                    victims.push(*victim);
                }
            }
            let handle = |id| crate::plugin::handle(crate::inbound::PlayerId(id));
            assert!(victims.contains(&handle(uid)), "{seen:?}");
            assert_eq!(
                victims.contains(&handle(arena.alice.id.0)),
                blast,
                "{seen:?}"
            );
            arena.clear_entities();
        }
        arena.h.shut_down();
    }
}

/// 点了 TNT 就下线：炸的时候他已经不在名单上，UUID 照样是他的，连锁点着的那块也是；
/// 名下没有人的 TNT 两样都没有。
///
/// Light the TNT and leave: he is off the roster by the time it blows, yet the UUID is still
/// his, for the TNT it sets off as well. TNT that nobody lit has neither.
#[test]
fn tnt_still_names_a_player_who_has_left() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    SPARED.store(0, Relaxed);
    for threads in [0, 2] {
        for (lit, leaves) in [(true, false), (true, true), (false, false)] {
            let mut arena = Arena::new(threads);
            arena.face_off(items::AIR, -6.0);
            let bob = arena.bob.id;
            let at = arena.at.add(Vec3::new(4.0, 0.0, 0.0));
            // 旁边再放一块，由这一炸点着。 / One more beside it, set off by this blast.
            let beside = BlockPos::containing(at.add(Vec3::new(2.0, 0.0, 0.0)));
            let region = arena.h.player_region(&arena.alice);
            region.chunks.set_block(beside, mc_bamboo_data::blocks::TNT);
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let tnt = world.spawn_tnt(BlockPos::containing(at), lit.then_some(bob.0));
            assert!(world.with_entity_mut(tnt, &mut |tnt| tnt.set_fuse(4)));
            if leaves {
                arena.h.leave(&arena.bob);
            }
            let mut sources = Vec::new();
            for _ in 0..60 {
                // 每一炸都要有东西挨到。 / Something for each blast to hit.
                arena.villager(1.0);
                arena.h.tick();
                for seen in std::mem::take(&mut *SEEN.lock().unwrap()) {
                    // 村民挤在一起也会掉血，那种没有直接来源。
                    // The crowd of villagers squeezes itself too, with no direct source.
                    if let Seen::Hurt(_, source, uuid) = seen
                        && source.direct != 0
                    {
                        assert_eq!(uuid, source.attacker_uuid);
                        sources.push(source);
                    }
                }
            }
            let (high, low) = arena.bob.uuid.as_u64_pair();
            let mut blasts: Vec<_> = sources.iter().map(|source| source.direct).collect();
            blasts.sort_unstable();
            blasts.dedup();
            assert_eq!(blasts.len(), 2, "{sources:?}");
            for source in &sources {
                assert_eq!(source.attacker_is_player, u8::from(lit), "{source:?}");
                let want = if lit {
                    (crate::plugin::handle(bob), abi::Uuid { high, low })
                } else {
                    (0, abi::Uuid::default())
                };
                assert_eq!((source.attacker, source.attacker_uuid), want, "{source:?}");
            }
            arena.h.shut_down();
        }
    }
}

/// 左键、右键、横扫和长矛点到玩家都派发，写法和点生物一样；取消左键就不打他。够不着、
/// 点自己不派发。
///
/// Left clicks, right clicks, sweeps and spears report players like mobs, and cancelling the
/// left click spares them. Out of reach and clicking oneself report nothing.
#[test]
fn clicking_a_player_is_reported_like_clicking_a_mob() {
    let _turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    for threads in [0, 2] {
        let mut arena = Arena::new(threads);
        let (alice, bob) = (arena.alice.id, arena.bob.id);
        let bob_handle = crate::plugin::handle(bob);
        let (high, low) = arena.bob.uuid.as_u64_pair();
        let use_bob = PlayRequest::Interact {
            entity_id: bob.0,
            hand: Hand::Main,
            location: Vec3::new(0.0, 1.0, 0.0),
            using_secondary_action: false,
        };
        let attacks = |seen: &[Seen]| -> Vec<abi::EntitySubject> {
            seen.iter()
                .filter_map(|seen| match seen {
                    Seen::Attack(e) => Some(e.subject),
                    _ => None,
                })
                .collect()
        };
        for spared in [true, false] {
            SPARED.store(if spared { bob_handle } else { 0 }, Relaxed);

            arena.face_off(items::IRON_SWORD, 2.0);
            let seen = arena.click(PlayRequest::Attack { entity_id: bob.0 });
            let targets = attacks(&seen);
            assert_eq!(targets.len(), 1, "{seen:?}");
            let target = targets[0];
            assert_eq!(target.entity, bob_handle);
            assert_eq!(target.entity_type, entity_type::PLAYER);
            assert_eq!(target.uuid, abi::Uuid { high, low });
            let there = arena.at.add(Vec3::new(2.0, 0.0, 0.0));
            assert_eq!(
                (target.location.x, target.location.y, target.location.z),
                (there.x, there.y, there.z)
            );
            let hurt = |arena: &Arena| arena.h.player(&arena.bob).health.health < 20.0;
            assert_eq!(hurt(&arena), !spared, "{seen:?}");

            // 主目标是村民，鲍勃在旁边挨横扫：先问村民，再问他。
            // The villager is the main target and Bob is swept beside it: the villager is
            // asked first.
            arena.face_off(items::IRON_SWORD, 2.6);
            let main = arena.villager(2.0);
            let seen = arena.click(PlayRequest::Attack { entity_id: main });
            let targets: Vec<_> = attacks(&seen).iter().map(|s| s.entity).collect();
            let main = crate::plugin::handle(crate::inbound::PlayerId(main));
            assert_eq!(targets, [main, bob_handle], "{seen:?}");
            assert_eq!(hurt(&arena), !spared, "{seen:?}");
            arena.clear_entities();

            arena.face_off(items::IRON_SPEAR, 2.0);
            let seen = arena.click(PlayRequest::PlayerAction {
                action: PlayerActionKind::Stab,
                pos: BlockPos::new(0, 0, 0),
                face: Direction::Down,
                sequence: 0,
            });
            let targets: Vec<_> = attacks(&seen).iter().map(|s| s.entity).collect();
            assert_eq!(targets, [bob_handle], "{seen:?}");
            assert_eq!(hurt(&arena), !spared, "{seen:?}");
        }

        arena.face_off(items::STICK, 2.0);
        let seen = arena.click(use_bob.clone());
        let [Seen::Click(e)] = seen[..] else {
            panic!("{seen:?}");
        };
        // 字段是网络编号，句柄是它加一。 / The field is the network id; the handle is one more.
        assert_eq!((e.entity, e.item, e.hand), (bob.0, items::STICK, 0));
        assert_eq!(e.entity as u64 + 1, bob_handle);
        assert_eq!(
            (e.target.owner, e.target.kind),
            (bob_handle, abi::DATA_PLAYER)
        );
        assert_eq!(e.player, crate::plugin::handle(alice));

        // 够不着，和点自己。 / Out of reach, then oneself.
        arena.face_off(items::STICK, 12.0);
        assert!(arena.click(use_bob).is_empty());
        assert!(
            arena
                .click(PlayRequest::Attack { entity_id: bob.0 })
                .is_empty()
        );
        for request in [
            PlayRequest::Attack { entity_id: alice.0 },
            PlayRequest::Interact {
                entity_id: alice.0,
                hand: Hand::Main,
                location: Vec3::default(),
                using_secondary_action: false,
            },
        ] {
            let seen = arena.click(request);
            assert!(seen.is_empty(), "{seen:?}");
        }
        arena.h.shut_down();
    }
}
