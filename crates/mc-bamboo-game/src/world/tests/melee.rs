use mc_bamboo_blocks::entity::{Entity, JavaRandom, mob::MobType};
use mc_bamboo_core::Vec3;
use mc_bamboo_data::registries::mob_effect;
use mc_bamboo_protocol::packet::play::GameMode;

use super::Harness;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Defense {
    None,
    Invulnerability,
    Shield,
}

#[derive(Debug, PartialEq)]
struct Hit {
    health: f32,
    poisoned: bool,
    shield_damage: Option<i32>,
    stunned_ticks: i32,
    player_delta: Vec3,
    attacker_position: Vec3,
    attacker_delta: Vec3,
    attacker_random: JavaRandom,
    remembered_target: bool,
    has_stung: bool,
    time_since_sting: i32,
}

fn scene(threads: usize) -> (Harness, super::Client) {
    let mut server = Harness::new(2);
    server
        .world
        .master
        .global
        .set_difficulty(crate::world_state::Difficulty::Normal);
    server
        .world
        .master
        .global
        .clock_named_mut("minecraft:overworld")
        .unwrap()
        .set_total_ticks(18_000);
    server.world.publish_global();
    let client = server.join_and_settle("Kitten");
    // 让近战目标通过首次启动前的 20 刻冷却。
    // Let the melee goal pass its initial 20-tick cooldown.
    for _ in 0..20 {
        server.tick();
    }
    server.set_entity_threads(threads);
    (server, client)
}

fn attack(kind: MobType, threads: usize, defense: Defense) -> Hit {
    let (mut server, client) = scene(threads);
    let player = server.region().players.get_mut(&client.id).unwrap();
    player.game_mode = GameMode::Survival;
    player.health.invulnerable_time = if defense == Defense::Invulnerability {
        400
    } else {
        0
    };
    player.yaw = -90.0;
    let pos = player.position().add(Vec3::new(0.5, 0.0, 0.0));
    if defense == Defense::Shield {
        player.inventory.slots[crate::inventory::OFF_HAND] =
            mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::SHIELD, 1);
        assert!(crate::player_shield::start(
            server.region(),
            client.id,
            mc_bamboo_core::Hand::Off
        ));
        let player = server.region().players.get_mut(&client.id).unwrap();
        player.weapon_use.as_mut().unwrap().remaining -= 10;
    }
    let mut attacker = Entity::by_mob_type(kind, pos);
    attacker.delta = Vec3::new(0.1, 0.0, 0.0);
    attacker.on_ground = true;
    attacker.with_mob(|_, mob| {
        mob.target = Some(client.id.0);
        if kind == MobType::Bee {
            mob.anger.end_time = 100_000;
            mob.anger.target = Some(*client.uuid.as_bytes());
        }
    });
    let uid = server.spawn_entity(attacker);
    server.tick();
    let attacker = server.region().entities.get(uid).unwrap();
    let mob = attacker.kind.mob().unwrap();
    let player = server.player(&client);
    Hit {
        health: player.health.health,
        poisoned: player.effects.has(mob_effect::POISON),
        shield_damage: mc_bamboo_blocks::durability::damage_of(
            &player.inventory.slots[crate::inventory::OFF_HAND],
        ),
        stunned_ticks: mob.ravager.stunned_tick,
        player_delta: player.motion.delta,
        attacker_position: attacker.position,
        attacker_delta: attacker.delta,
        attacker_random: attacker.random,
        remembered_target: attacker
            .last_hurt_mob
            .is_some_and(|(id, _)| id == client.id.0),
        has_stung: mob.bee.has_stung(),
        time_since_sting: mob.bee.time_since_sting,
    }
}

fn compare(kind: MobType, defense: Defense) {
    let precise = attack(kind, 0, defense);
    let parallel = attack(kind, 4, defense);
    let landed = defense == Defense::None;
    assert_eq!(precise.health < 20.0, landed, "{kind:?} {precise:?}");
    assert_eq!(precise.remembered_target, landed);
    assert_eq!(
        precise.poisoned,
        landed && matches!(kind, MobType::Bee | MobType::CaveSpider)
    );
    if kind == MobType::Bee {
        assert_eq!(
            (precise.has_stung, precise.time_since_sting),
            (landed, i32::from(landed))
        );
    }
    if defense == Defense::Shield {
        assert!(precise.shield_damage.is_some_and(|wear| wear > 0));
    }
    assert_eq!(parallel, precise, "{kind:?}, {defense:?}");
}

#[test]
fn cave_spider_melee() {
    for defense in [Defense::None, Defense::Invulnerability] {
        compare(MobType::CaveSpider, defense);
    }
}

#[test]
fn bee_melee() {
    for defense in [Defense::None, Defense::Invulnerability] {
        compare(MobType::Bee, defense);
    }
}

#[test]
fn ravager_landed_melee() {
    compare(MobType::Ravager, Defense::None);
}

#[test]
fn ravager_refused_melee() {
    compare(MobType::Ravager, Defense::Invulnerability);
}

#[test]
fn ravager_blocked_melee() {
    compare(MobType::Ravager, Defense::Shield);
}

#[test]
fn mob_melee_on_the_last_invulnerable_tick() {
    fn run(threads: usize, victim_first: bool) -> (f32, bool) {
        let (mut server, client) = scene(threads);
        let pos = server.player(&client).position();
        let mut cow = Entity::cow(pos);
        cow.with_mob(|_, mob| {
            mob.no_ai = true;
            mob.invulnerable_time = 1;
        });
        let spider = Entity::by_mob_type(MobType::CaveSpider, pos.add(Vec3::new(0.5, 0.0, 0.0)));
        let (attacker, victim) = if victim_first {
            let victim = server.spawn_entity(cow);
            (server.spawn_entity(spider), victim)
        } else {
            let attacker = server.spawn_entity(spider);
            (attacker, server.spawn_entity(cow))
        };
        server.region().entities.with_mut(attacker, |me| {
            me.with_mob(|_, mob| mob.target = Some(victim));
        });
        server.tick();
        let cow = server.region().entities.get(victim).unwrap();
        let mob = cow.kind.mob().unwrap();
        (mob.health, mob.effects.has(mob_effect::POISON))
    }

    for victim_first in [true, false] {
        let precise = run(0, victim_first);
        assert_eq!(
            precise,
            if victim_first {
                (8.0, true)
            } else {
                (10.0, false)
            }
        );
        assert_eq!(run(4, victim_first), precise, "victim_first={victim_first}");
    }
}
