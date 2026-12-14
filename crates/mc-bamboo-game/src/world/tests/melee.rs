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
    ShieldStun,
}

#[derive(Debug, PartialEq)]
struct Hit {
    health: f32,
    poisoned: bool,
    withered: bool,
    hungry: bool,
    fire_ticks: i32,
    sounds: Vec<i32>,
    stinger_metadata: bool,
    impact_before_damage: bool,
    smash_event: bool,
    nearby_lift: Option<f64>,
    shield_damage: Option<i32>,
    stunned_ticks: i32,
    player_delta: Vec3,
    attacker_position: Vec3,
    attacker_delta: Vec3,
    attacker_random: JavaRandom,
    world_random_seed: i64,
    anger_at_player: bool,
    targeting_player: bool,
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

fn attack(kind: MobType, threads: usize, defense: Defense, retaliate: bool) -> Hit {
    attack_with(kind, threads, defense, retaliate, 0.0, |_, _| {})
}

fn attack_with(
    kind: MobType,
    threads: usize,
    defense: Defense,
    retaliate: bool,
    victim_lift: f64,
    equip: impl FnOnce(&mut Entity, &mut mc_bamboo_blocks::entity::mob::Mob),
) -> Hit {
    let (mut server, client) = scene(threads);
    let region = server.region();
    let player = region.players.get_mut(&client.id).unwrap();
    if victim_lift > 0.0 {
        let position = player.position().add(Vec3::new(0.0, victim_lift, 0.0));
        player.set_position(&mut region.player_grid, position);
        player.on_ground = false;
    }
    player.game_mode = GameMode::Survival;
    player.health.invulnerable_time = if defense == Defense::Invulnerability {
        400
    } else {
        0
    };
    player.yaw = if kind == MobType::Creaking {
        90.0
    } else {
        -90.0
    };
    let pos = player.position().add(Vec3::new(0.5, 0.0, 0.0));
    if matches!(defense, Defense::Shield | Defense::ShieldStun) {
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
    if kind.is_zombie() {
        attacker.remaining_fire_ticks = 100;
    }
    attacker.with_mob(|_, mob| {
        if retaliate {
            mob.last_hurt_by_mob = Some(client.id.0);
            mob.last_hurt_by_mob_timestamp = 1;
        } else {
            mob.target = Some(client.id.0);
        }
        if kind == MobType::Rabbit {
            use mc_bamboo_blocks::entity::mob::rabbit;
            rabbit::set_variant(mob, rabbit::Variant::Evil);
        }
        if kind == MobType::Warden {
            mob.warden
                .anger
                .increase_anger(client.id.0, *client.uuid.as_bytes(), 120, true);
            mob.attributes
                .set_base(mc_bamboo_data::registries::attribute::ATTACK_DAMAGE, 4.0);
        }
        if let Some(brain) = &mut mob.brain {
            use mc_bamboo_blocks::entity::mob::brain::{
                Activity,
                memory::{MemoryType, MemoryValue, NearestVisible},
            };
            brain
                .memories
                .set(MemoryType::AttackTarget, MemoryValue::Entity(client.id.0));
            brain.memories.set(
                MemoryType::NearestVisibleLivingEntities,
                MemoryValue::Visible(NearestVisible::new(vec![client.id.0].into(), vec![None])),
            );
            if kind == MobType::Warden {
                brain
                    .memories
                    .set_with_ttl(MemoryType::SonicBoomCooldown, MemoryValue::Unit, 40);
            }
            for sensor in &mut brain.sensors {
                sensor.time_to_tick = 10;
            }
            brain.set_active_activity_if_possible(Activity::Fight);
        }
        if kind == MobType::Bee {
            mob.anger.end_time = 100_000;
            mob.anger.target = Some(*client.uuid.as_bytes());
        }
    });
    attacker.with_mob(equip);
    let nearby = attacker.kind.mob().and_then(|mob| {
        (mob.equipment
            .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand)
            .item
            == mc_bamboo_data::items::MACE)
            .then(|| {
                let mut bystander = Entity::cow(pos.add(Vec3::new(1.0, 0.0, 0.0)));
                bystander.with_mob(|_, m| m.no_ai = true);
                server.spawn_entity(bystander)
            })
    });
    client.take_frames();
    let uid = server.spawn_entity(attacker);
    if defense == Defense::ShieldStun {
        server
            .region()
            .entities
            .with_mut(uid, |row| row.random = JavaRandom::new(0));
    }
    server.tick();
    let world_random_seed = server.region().random.source().seed();
    let attacker = server.region().entities.get(uid).unwrap();
    let mob = attacker.kind.mob().unwrap();
    let nearby_lift = nearby
        .and_then(|id| server.region().entities.get(id))
        .map(|row| row.delta.y);
    let player = server.player(&client);
    let frames = client.take_frames();
    let impact = i32::from(mc_bamboo_data::sounds::sound_event(
        "minecraft:entity.warden.attack_impact",
    ));
    let warden_sound = frames.iter().position(|f| {
        f.id == super::clientbound::SOUND
            && super::Reader::new(&f.body).varint().ok() == Some(impact + 1)
    });
    let damage = frames
        .iter()
        .position(|f| f.id == super::clientbound::DAMAGE_EVENT);
    Hit {
        health: player.health.health,
        poisoned: player.effects.has(mob_effect::POISON),
        withered: player.effects.has(mob_effect::WITHER),
        hungry: player.effects.has(mob_effect::HUNGER),
        fire_ticks: player.environment.remaining_fire_ticks,
        stinger_metadata: sent_stinger(&frames, client.id.0),
        nearby_lift,
        smash_event: frames.iter().any(|f| {
            f.id == super::clientbound::LEVEL_EVENT
                && super::Reader::new(&f.body).i32().ok() == Some(2013)
        }),
        impact_before_damage: warden_sound.zip(damage).is_some_and(|(a, b)| a < b),
        sounds: super::sound_event_ids(&frames),
        shield_damage: mc_bamboo_blocks::durability::damage_of(
            &player.inventory.slots[crate::inventory::OFF_HAND],
        ),
        stunned_ticks: mob.ravager.stunned_tick,
        player_delta: player.motion.delta,
        attacker_position: attacker.position,
        attacker_delta: attacker.delta,
        attacker_random: attacker.random,
        world_random_seed,
        anger_at_player: mob.anger.target == Some(*client.uuid.as_bytes()),
        targeting_player: mob.target == Some(client.id.0),
        remembered_target: attacker
            .last_hurt_mob
            .is_some_and(|(id, _)| id == client.id.0),
        has_stung: mob.bee.has_stung(),
        time_since_sting: mob.bee.time_since_sting,
    }
}

fn compare(kind: MobType, defense: Defense) {
    let precise = attack(kind, 0, defense, false);
    let parallel = attack(kind, 4, defense, false);
    let landed = defense == Defense::None;
    assert_eq!(precise.health < 20.0, landed, "{kind:?} {precise:?}");
    let records = !matches!(
        kind,
        MobType::Hoglin | MobType::Zoglin | MobType::IronGolem | MobType::Bee
    );
    assert_eq!(precise.remembered_target, landed && records);
    assert_eq!(precise.withered, landed && kind == MobType::WitherSkeleton);
    assert_eq!(precise.hungry, landed && kind == MobType::Husk);
    assert_eq!(
        precise.poisoned,
        landed && matches!(kind, MobType::Bee | MobType::CaveSpider)
    );
    if kind == MobType::Bee {
        assert_eq!(precise.anger_at_player, !landed);
        assert_eq!(precise.targeting_player, !landed);
        assert_eq!(
            (precise.has_stung, precise.time_since_sting),
            (landed, i32::from(landed))
        );
    }
    if matches!(defense, Defense::Shield | Defense::ShieldStun) {
        assert!(precise.shield_damage.is_some_and(|wear| wear > 0));
    }
    if defense == Defense::ShieldStun {
        // 格挡时设为 40，随后同刻 Ravager.aiStep 递减一次。
        // Blocking sets 40 before Ravager.aiStep decrements it in the same tick.
        assert_eq!(parallel.stunned_ticks, 39);
        assert!(
            parallel
                .sounds
                .contains(&i32::from(mc_bamboo_data::sounds::sound_event(
                    "minecraft:entity.ravager.stunned",
                )))
        );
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
    compare(MobType::Ravager, Defense::ShieldStun);
}

macro_rules! compare_melee {
    ($($case:ident: $kind:ident),* $(,)?) => {$(
        #[test]
        fn $case() {
            for defense in [Defense::None, Defense::Invulnerability] {
                compare(MobType::$kind, defense);
            }
        }
    )*};
}

compare_melee! {
    zombie_melee: Zombie,
    husk_melee: Husk,
    wither_skeleton_melee: WitherSkeleton,
    panda_melee: Panda,
    rabbit_melee: Rabbit,
    iron_golem_melee: IronGolem,
    warden_melee: Warden,
    creaking_melee: Creaking,
    hoglin_melee: Hoglin,
    zoglin_melee: Zoglin,
}

#[test]
fn a_spider_that_acquires_its_target_during_compute_uses_the_real_hurt_result() {
    for defense in [Defense::None, Defense::Invulnerability] {
        let hit = attack(MobType::CaveSpider, 4, defense, true);
        let landed = defense == Defense::None;
        assert_eq!(hit.health, if landed { 18.0 } else { 20.0 });
        assert_eq!((hit.poisoned, hit.remembered_target), (landed, landed));
    }
}

#[test]
fn mob_melee_on_the_last_invulnerable_tick() {
    fn run(
        threads: usize,
        victim_first: bool,
        hooks: Option<mc_bamboo_plugin::HookTable>,
    ) -> (f32, bool) {
        let (mut server, client) = scene(threads);
        if let Some(hooks) = hooks {
            server.world.install_plugins(hooks, false);
        }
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

    let precise_noop = std::env::var("BAMBOO_TEST_PLUGIN").as_deref() == Ok("noop-precise");
    for victim_first in [true, false] {
        let precise = run(0, victim_first, None);
        assert_eq!(
            precise,
            if victim_first {
                (8.0, true)
            } else {
                (10.0, false)
            }
        );
        // 并行提交读到牛刻末的无敌时间。中毒必须跟随此时的伤害结果。
        // Parallel commit sees the cow after its tick. Poison must follow that hurt result.
        let parallel = (8.0, true);
        assert_eq!(
            run(4, victim_first, None),
            if precise_noop { precise } else { parallel },
        );
        assert_eq!(
            run(4, victim_first, Some(mc_bamboo_plugin::parallel_noop())),
            parallel,
        );
        assert_eq!(
            run(4, victim_first, Some(mc_bamboo_plugin::noop())),
            precise
        );
    }
}

struct MobHit {
    health: f32,
    attacker_delta: Vec3,
    victim_delta: Vec3,
    victim_fire: i32,
    stinger_metadata: bool,
    hunger_duration: Option<i32>,
    has_stung: bool,
    sounds: Vec<i32>,
}

fn attack_cow(kind: MobType, threads: usize, refused: bool) -> MobHit {
    attack_cow_with(kind, threads, refused, |_, _| {})
}

fn attack_cow_with(
    kind: MobType,
    threads: usize,
    refused: bool,
    equip: impl FnOnce(&mut Entity, &mut mc_bamboo_blocks::entity::mob::Mob),
) -> MobHit {
    let (mut server, client) = scene(threads);
    let position = server
        .player(&client)
        .position()
        .add(Vec3::new(4.0, 0.0, 0.0));
    let mut cow = Entity::cow(position);
    cow.on_ground = true;
    cow.with_mob(|_, mob| {
        mob.no_ai = true;
        mob.attributes
            .set_base(mc_bamboo_data::registries::attribute::MAX_HEALTH, 80.0);
        mob.health = 80.0;
        mob.invulnerable_time = if refused { 400 } else { 0 };
    });
    let victim = server.spawn_entity(cow);
    let victim_uuid = server.region().entities.get(victim).unwrap().uuid;
    let mut attacker = Entity::by_mob_type(kind, position.add(Vec3::new(0.5, 0.0, 0.0)));
    attacker.on_ground = true;
    if kind.is_zombie() {
        attacker.remaining_fire_ticks = 100;
    }
    attacker.with_mob(|_, mob| {
        mob.target = Some(victim);
        if kind == MobType::Rabbit {
            use mc_bamboo_blocks::entity::mob::rabbit;
            rabbit::set_variant(mob, rabbit::Variant::Evil);
        }
        if kind == MobType::Bee {
            mob.anger.end_time = 100_000;
            mob.anger.target = Some(victim_uuid);
        }
    });
    attacker.with_mob(equip);
    let attacker = server.spawn_entity(attacker);
    client.take_frames();
    server.tick();
    let attacker = server.region().entities.get(attacker).unwrap();
    let mob = attacker.kind.mob().unwrap();
    let cow = server.region().entities.get(victim).unwrap();
    let frames = client.take_frames();
    MobHit {
        attacker_delta: attacker.delta,
        stinger_metadata: sent_stinger(&frames, victim),
        health: cow.kind.mob().unwrap().health,
        victim_delta: cow.delta,
        victim_fire: cow.remaining_fire_ticks,
        hunger_duration: cow
            .kind
            .mob()
            .unwrap()
            .effects
            .get(mob_effect::HUNGER)
            .map(|effect| effect.duration),
        has_stung: mob.bee.has_stung(),
        sounds: super::sound_event_ids(&frames),
    }
}

#[test]
fn mob_hit_effects_follow_the_committed_damage() {
    for threads in [0, 4] {
        for (kind, sound) in [
            (MobType::Bee, "minecraft:entity.bee.sting"),
            (MobType::Panda, "minecraft:entity.panda.bite"),
            (MobType::Rabbit, "minecraft:entity.rabbit.attack"),
            (MobType::IronGolem, "minecraft:entity.iron_golem.attack"),
        ] {
            for landed in [true, false] {
                let hit = attack_cow(kind, threads, !landed);
                assert_eq!(
                    hit.health < 80.0,
                    landed,
                    "{kind:?} {threads} {:?}",
                    hit.health
                );
                assert_eq!(hit.has_stung, landed && kind == MobType::Bee);
                let sound = i32::from(mc_bamboo_data::sounds::sound_event(sound));
                assert_eq!(
                    hit.sounds.contains(&sound),
                    landed || kind == MobType::IronGolem,
                    "{kind:?} {threads} {landed}"
                );
                if kind == MobType::IronGolem {
                    assert_eq!(hit.victim_delta.y > 0.3, landed);
                }
            }
        }
    }
}

#[test]
fn extra_knockback_and_attacker_slowdown_require_accepted_mob_damage() {
    for threads in [0, 4] {
        for refused in [true, false] {
            let attack = |strength| {
                attack_cow_with(MobType::Panda, threads, refused, |me, mob| {
                    me.delta.x = 0.1;
                    mob.attributes.set_base(
                        mc_bamboo_data::registries::attribute::ATTACK_KNOCKBACK,
                        strength,
                    );
                })
            };
            let normal = attack(0.0);
            let extra = attack(2.0);
            assert_eq!(extra.health < 80.0, !refused);
            assert_eq!(normal.attacker_delta == extra.attacker_delta, refused);
            assert_eq!(normal.victim_delta == extra.victim_delta, refused);
        }
    }
}

#[test]
fn visible_golem_player_lift() {
    for threads in [0, 4] {
        let hit = attack(MobType::IronGolem, threads, Defense::None, false);
        assert!(hit.player_delta.y >= f64::from(0.4_f32), "{hit:?}");
        let refused = attack(MobType::IronGolem, threads, Defense::Invulnerability, false);
        // 拒绝伤害时也会水平推挤，纵向只剩重力和空气阻力。
        // Rejected hits still push sideways. Only gravity and air drag affect Y.
        assert_eq!(refused.health, 20.0);
        assert!(refused.player_delta.x < 0.0);
        assert_eq!(refused.player_delta.y, -0.08 * f64::from(0.98_f32));
    }
}

#[test]
fn visible_hoglin_block_throws_the_player() {
    for kind in [MobType::Hoglin, MobType::Zoglin] {
        for threads in [0, 4] {
            let hit = attack(kind, threads, Defense::Shield, false);
            assert_eq!(hit.health, 20.0);
            assert!(hit.shield_damage.is_some_and(|n| n > 0));
            assert!(hit.player_delta.y > 0.0, "{kind:?} {hit:?}");
        }
    }
}

macro_rules! attack_sound {
    ($($case:ident: $kind:ident, $sound:literal),* $(,)?) => {$(
        #[test]
        fn $case() {
            let sound = i32::from(mc_bamboo_data::sounds::sound_event($sound));
            for defense in [Defense::None, Defense::Invulnerability] {
                let hit = attack(MobType::$kind, 0, defense, false);
                let landed = defense == Defense::None;
                assert_eq!(hit.health < 20.0, landed, "{hit:?}");
                assert_eq!(hit.sounds.contains(&sound), landed, "{hit:?}");
                assert_eq!(attack(MobType::$kind, 4, defense, false), hit);
            }
        }
    )*};
}
attack_sound! {
    visible_axolotl_sound: Axolotl, "minecraft:entity.axolotl.attack",
    visible_dolphin_sound: Dolphin, "minecraft:entity.dolphin.attack",
    visible_creaking_sound: Creaking, "minecraft:entity.creaking.attack",
}

#[test]
fn visible_husk_hunger_on_mobs() {
    for threads in [0, 4] {
        for refused in [true, false] {
            let hit = attack_cow(MobType::Husk, threads, refused);
            assert_eq!(hit.health < 80.0, !refused);
            assert_eq!(hit.hunger_duration, (!refused).then_some(140));
        }
    }
}

#[test]
fn visible_zombie_fire_on_mobs() {
    for threads in [0, 4] {
        for refused in [true, false] {
            let hit = attack_cow(MobType::Zombie, threads, refused);
            assert_eq!(hit.health < 80.0, !refused);
            assert_eq!(
                hit.victim_fire > 0,
                !refused,
                "fire ticks {}",
                hit.victim_fire
            );
        }
    }
}

fn sent_stinger(frames: &[super::Frame], uid: i32) -> bool {
    frames.iter().any(|frame| {
        let mut reader = super::Reader::new(&frame.body);
        frame.id == super::clientbound::SET_ENTITY_DATA
            && reader.varint().ok() == Some(uid)
            && reader
                .remaining()
                .windows(3)
                .any(|bytes| bytes == [13, 1, 1])
    })
}

#[test]
fn visible_stinger_metadata_on_living_targets() {
    for threads in [0, 4] {
        for refused in [false, true] {
            let defense = if refused {
                Defense::Invulnerability
            } else {
                Defense::None
            };
            assert_eq!(
                attack(MobType::Bee, threads, defense, false).stinger_metadata,
                !refused
            );
            assert_eq!(
                attack_cow(MobType::Bee, threads, refused).stinger_metadata,
                !refused
            );
        }
    }
}

#[test]
fn visible_warden_impact_precedes_player_damage() {
    for threads in [0, 4] {
        let hit = attack(MobType::Warden, threads, Defense::None, false);
        assert!(hit.impact_before_damage, "{hit:?}");
    }
}

#[test]
fn visible_weapon_mace_smash() {
    use mc_bamboo_protocol::{item::ItemStack, packet::play::EquipmentSlot};
    for threads in [0, 4] {
        for refused in [false, true] {
            let defense = if refused {
                Defense::Invulnerability
            } else {
                Defense::None
            };
            let smash = |lift| {
                attack_with(MobType::Zombie, threads, defense, false, lift, |me, mob| {
                    me.fall_distance = 2.0;
                    me.on_ground = false;
                    mob.equipment.set(
                        EquipmentSlot::MainHand,
                        ItemStack::new(mc_bamboo_data::items::MACE, 1),
                    );
                })
            };
            let air = i32::from(mc_bamboo_data::sounds::sound_event(
                "minecraft:item.mace.smash_air",
            ));
            let ground = i32::from(mc_bamboo_data::sounds::sound_event(
                "minecraft:item.mace.smash_ground",
            ));
            // 音效取决于受击者脚下，攻击者在两种场景里都在下落。
            // The victim's footing selects the sound. The attacker is falling in both cases.
            for (lift, expected, other) in [(0.0, ground, air), (0.5, air, ground)] {
                let hit = smash(lift);
                assert_eq!(hit.smash_event, !refused);
                assert_eq!(hit.nearby_lift.unwrap() > 0.5, !refused);
                assert_eq!(hit.health < 12.0, !refused, "{hit:?}");
                assert_eq!(hit.sounds.contains(&expected), !refused, "{hit:?}");
                assert!(!hit.sounds.contains(&other));
            }
        }
    }
}

#[test]
fn visible_weapon_lunge_on_landed_and_refused_hits() {
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry},
        item::ItemStack,
        packet::play::EquipmentSlot,
    };
    let lunge = mc_bamboo_data::registries::SYNCED_REGISTRIES
        .iter()
        .find(|r| r.name == "minecraft:enchantment")
        .unwrap()
        .entries
        .iter()
        .position(|name| *name == "minecraft:lunge")
        .unwrap() as i32;
    for threads in [0, 4] {
        for defense in [Defense::None, Defense::Invulnerability] {
            let hit = attack_with(MobType::Zombie, threads, defense, false, 0.0, |_, mob| {
                let mut patch = ComponentPatch::new();
                patch.put(
                    mc_bamboo_data::registries::data_component_type::ENCHANTMENTS,
                    PatchEntry::Set(ComponentValue::Enchantments(vec![(lunge, 2)])),
                );
                let mut weapon = ItemStack::new(mc_bamboo_data::items::IRON_SWORD, 1);
                (weapon.added, weapon.removed) = patch.to_opaque();
                mob.equipment.set(EquipmentSlot::MainHand, weapon);
            });
            assert_eq!(hit.health < 20.0, defense == Defense::None);
            assert!(
                hit.sounds
                    .contains(&i32::from(mc_bamboo_data::sounds::sound_event(
                        "minecraft:item.spear.lunge_2"
                    )))
            );
            assert!(
                (hit.attacker_delta.x.powi(2) + hit.attacker_delta.z.powi(2)) > 0.09,
                "{hit:?}"
            );
        }
    }
}
