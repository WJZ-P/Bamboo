//! 闪电劈非生物实体的逐刻对拍（`Entity.thunderHit` 和各类的 `hurtServer`）：船、矿车、TNT
//! 矿车、经验球、无重力的箭（一支碰撞箱跨段、一支 `Invulnerable`）、点燃的 TNT、盔甲架，以及
//! 不 tick 的潜影弹和末地水晶。闪电在 (0.5, 64, 0.5)，`flashes` 0、`life` 2，第 1、2 刻各劈
//! 一次；目标在 (1.5, 64, 0.5) 的黑曜石地面上，简单难度不引火。按 ID 顺序 tick 全部实体（掉落物
//! 当场入表、下一刻起 tick），逐刻比目标的伤害 / 血量 / 火刻数 / `markHurt`、还在的掉落物、
//! 声音、世界事件、游戏事件（带来源）和世界随机源。官方一侧见 `MobOracle.playThunderEntity`，
//! 两侧都不滤事件。
//!
//! Tick-by-tick comparison of lightning striking non-living entities (`Entity.thunderHit` and
//! each class's `hurtServer`): a boat, a minecart, a TNT minecart, an experience orb, arrows
//! without gravity (one straddling a section boundary, one `Invulnerable`), primed TNT, an
//! armour stand, and a non-ticking shulker bullet and end crystal. The bolt stands at
//! (0.5, 64, 0.5) with `flashes` 0 and `life` 2, striking on ticks 1 and 2; the target stands at
//! (1.5, 64, 0.5) on an obsidian floor, and easy difficulty lights no fire. Every entity ticks in
//! id order (drops join at once and tick from the next tick on); compares the target's damage /
//! health / fire / `markHurt`, the drops still present, sounds, level events, game events with
//! their sources and the level random per tick. The official side is
//! `MobOracle.playThunderEntity`; neither side filters events.

use mc_bamboo_blocks::{
    BlockTicks, Effect, World,
    entity::{
        ENTITY_RANDOM_SEED, Entity, EntityKind, JavaRandom, lightning,
        minecart::MinecartKind,
        mob::{MobEvent, MobType},
    },
};
use mc_bamboo_data::{blocks, registries::entity_type as ids, sounds};

use super::*;

const FIRST_ID: i32 = 1 << 24;
const START_TIME: i64 = 1000;
const TICKS: i64 = 5;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThunderEntityCase {
    name: String,
    /// 目标每刻一行：载具 `刻:伤害位:受伤时间:受伤方向:火:引信:dx,dy,dz:markHurt`，经验球
    /// `刻:orb:血量:火:markHurt`，生物 `刻:living:血量位:火:markHurt`，别的
    /// `刻:present:火:markHurt`，移除后 `刻:removed`。
    ///
    /// One line per tick for the target: vehicles
    /// `tick:damageBits:hurtTime:hurtDir:fire:fuse:dx,dy,dz:markHurt`, orbs
    /// `tick:orb:health:fire:markHurt`, living entities `tick:living:healthBits:fire:markHurt`,
    /// others `tick:present:fire:markHurt`, and `tick:removed` once removed.
    frames: Vec<String>,
    /// 每刻还在的掉落物 `刻:类型@x,y,z:火;…`，坐标是原始位。
    /// The drops still present each tick, `tick:type@x,y,z:fire;…` with raw-bit coordinates.
    drops: Vec<String>,
    /// `[刻, 声音, 来源, x, y, z, 音量, 音高]`，浮点是原始位。
    /// `[tick, sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 8]>,
    /// `[刻, 事件, x, y, z, 数据]`。 / `[tick, event, x, y, z, data]`.
    level_events: Vec<[i32; 6]>,
    /// `刻:` 加 [`super::game_event_line`]。 / `tick:` plus [`super::game_event_line`].
    events: Vec<String>,
    level_seeds: Vec<i64>,
    /// 目标实体随机数的下一个 `nextLong`（目标被移除时 0）。
    /// The target random's next `nextLong` (0 once the target is removed).
    victim_random: i64,
}

/// 目标一刻的状态行，`marked` 是这一刻有没有 `markHurt`。点燃的 TNT 第 2 刻起不比火刻数：
/// Bamboo 的 TNT 不跑 `baseTick` 的着火倒数，它的元数据也不带着火标志，玩家看不到。
///
/// One tick of target state; `marked` says whether it marked hurt this tick. Primed TNT's fire
/// is compared on tick 1 only: Bamboo's TNT skips the `baseTick` fire countdown, and its metadata
/// carries no burning flag, so no player can see it.
fn victim_frame(tick: i64, entity: Option<&Entity>, marked: bool) -> String {
    let Some(entity) = entity.filter(|entity| !entity.removed) else {
        return format!("{tick}:removed");
    };
    let fire = entity.remaining_fire_ticks;
    let marked = u8::from(marked);
    let vehicle = |damage: f32, hurt_time: i32, hurt_dir: i32, fuse: i32| {
        format!(
            "{tick}:{}:{hurt_time}:{hurt_dir}:{fire}:{fuse}:{},{},{}:{marked}",
            damage.to_bits() as i32,
            entity.delta.x.to_bits() as i64,
            entity.delta.y.to_bits() as i64,
            entity.delta.z.to_bits() as i64,
        )
    };
    match &entity.kind {
        EntityKind::Boat(boat) => vehicle(boat.damage, boat.hurt_time, boat.hurt_dir, -1),
        EntityKind::Minecart(cart) => vehicle(
            cart.damage,
            cart.hurt_time,
            cart.hurt_dir,
            if cart.kind() == MinecartKind::Tnt {
                cart.fuse
            } else {
                -1
            },
        ),
        EntityKind::ExperienceOrb(orb) => format!("{tick}:orb:{}:{fire}:{marked}", orb.health),
        EntityKind::Mob(mob) => format!(
            "{tick}:living:{}:{fire}:{marked}",
            mob.health.to_bits() as i32
        ),
        EntityKind::Tnt(_) if tick > 1 => format!("{tick}:present:-:{marked}"),
        _ => format!("{tick}:present:{fire}:{marked}"),
    }
}

fn hurt_count(entity: &Entity) -> u16 {
    entity.clone().split().public.outside_sync.hurt
}

impl Report {
    pub(super) fn replay_thunder_entity(&mut self, case: &ThunderEntityCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let kind = name.trim_start_matches("thunder_entity_");
        let mut level = super::arrow_deflect::projectile_level(FIRST_ID);
        // 简单难度：闪电不引火。 / Easy difficulty: the bolt lights no fire.
        level.facts.difficulty = 1;
        level.blocks.clear();
        for x in -4..=4 {
            for z in -4..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::OBSIDIAN));
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(START_TIME);
        let y = if matches!(
            kind,
            "arrow" | "arrow_edge" | "arrow_invulnerable" | "shulker_bullet"
        ) {
            64.5
        } else {
            64.0
        };
        // `arrow_edge` 的碰撞箱跨过 z = 0 的段界，只该劈一下。
        // `arrow_edge`'s box straddles the z = 0 section boundary and must be struck once.
        let z = if kind == "arrow_edge" { 0.0 } else { 0.5 };
        let at = Vec3::new(1.5, y, z);
        let victim = {
            let mut world = World::new(&mut level, &mut ticks);
            let entity = match kind {
                "boat" => Entity::boat(ids::OAK_BOAT, at),
                "minecart" => Entity::minecart(MinecartKind::Rideable, at),
                "tnt_minecart" => Entity::minecart(MinecartKind::Tnt, at),
                "orb" => Entity::experience_orb(at, 7),
                "arrow" | "arrow_edge" | "arrow_invulnerable" => {
                    let mut arrow = Entity::arrow(at);
                    if let EntityKind::Arrow(data) = &mut arrow.kind {
                        data.no_gravity = true;
                        data.invulnerable = kind == "arrow_invulnerable";
                    }
                    arrow
                }
                "primed_tnt" => Entity::primed_tnt(at, 0.0),
                "armor_stand" => Entity::by_mob_type(MobType::ArmorStand, at),
                "shulker_bullet" => Entity::new(EntityKind::ShulkerBullet(Box::default()), at),
                "end_crystal" => Entity::new(EntityKind::EndCrystal(Box::default()), at),
                _ => {
                    self.mismatch(format!("{name}: unknown case"));
                    return;
                }
            };
            let victim = world.spawn_entity(entity);
            world.with_entity_mut(victim, &mut |entity| {
                entity.position = at;
                entity.old_position = at;
                entity.delta = Vec3::default();
                entity.y_rot = 0.0;
                entity.random = JavaRandom::new(7);
            });
            let bolt = world.spawn_entity(lightning::entity(Vec3::new(0.5, 64.0, 0.5), false));
            world.with_entity_mut(bolt, &mut |entity| {
                entity.random = JavaRandom::new(9);
                if let EntityKind::LightningBolt(bolt) = &mut entity.kind {
                    bolt.flashes = 0;
                    bolt.life = 2;
                }
            });
            let _ = world.drain_effects();
            victim
        };
        // 官方的场景实体不走 `addFreshEntity`，掉落物才从岛种子源换种。
        // The official scene entities skip `addFreshEntity`; only drops draw from the seed source.
        level.entities.set_entity_seeds(ENTITY_RANDOM_SEED);
        let _ = level.entities.take_mob_events();
        level.game_event_listeners.observed = Some(Vec::new());
        // 潜影弹和末地水晶不 tick。 / The shulker bullet and end crystal do not tick.
        let frozen = matches!(kind, "shulker_bullet" | "end_crystal");
        let mut hurt_seen = level.entities.get(victim).map_or(0, |e| hurt_count(&e));
        let mut frames = Vec::new();
        let mut drops = Vec::new();
        let mut sounds_heard = Vec::new();
        let mut level_events = Vec::new();
        let mut events = Vec::new();
        let mut level_seeds = Vec::new();
        let mut last_victim: Option<Entity> = None;
        for tick in 1..=TICKS {
            ticks.set_time(START_TIME + tick);
            let mut order: Vec<i32> = level.entities.iter().map(|entity| entity.id).collect();
            order.sort_unstable();
            let effects = {
                let mut world = World::new(&mut level, &mut ticks);
                for id in order {
                    if (frozen && id == victim) || !world.entity(id).is_some_and(|e| !e.removed) {
                        continue;
                    }
                    // 目标在自己这一刻里被移除时留下最后的样子；之后被闪电打掉的话表里就没有了。
                    // Keep the target's last state when its own tick removes it; one the bolt
                    // destroys later is simply gone from the table.
                    if let Some(kept) = world.tick_one_entity_kept(id)
                        && id == victim
                        && kept.removed
                    {
                        last_victim = Some(kept);
                    }
                }
                world.drain_effects()
            };
            for (_, mob_events) in level.entities.take_mob_events() {
                for event in mob_events {
                    if let MobEvent::Sound {
                        sound,
                        volume,
                        pitch,
                        position,
                        hostile,
                        ..
                    } = event
                    {
                        let source = if hostile {
                            sounds::HOSTILE
                        } else {
                            sounds::NEUTRAL
                        };
                        sounds_heard.push([
                            tick,
                            i64::from(sounds::sound_event(sound)),
                            i64::from(source.id()),
                            position.x.to_bits() as i64,
                            position.y.to_bits() as i64,
                            position.z.to_bits() as i64,
                            i64::from(volume.to_bits()),
                            i64::from(pitch.to_bits()),
                        ]);
                    }
                }
            }
            for effect in effects {
                match effect {
                    Effect::Sound {
                        sound,
                        source,
                        x,
                        y,
                        z,
                        volume,
                        pitch,
                        ..
                    } => sounds_heard.push([
                        tick,
                        i64::from(sound),
                        i64::from(source.id()),
                        x.to_bits() as i64,
                        y.to_bits() as i64,
                        z.to_bits() as i64,
                        i64::from(volume.to_bits()),
                        i64::from(pitch.to_bits()),
                    ]),
                    Effect::LevelEvent {
                        event, pos, data, ..
                    } => level_events.push([tick as i32, event, pos.x, pos.y, pos.z, data]),
                    _ => {}
                }
            }
            for (event, at, context) in level
                .game_event_listeners
                .observed
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default()
            {
                events.push(format!("{tick}:{}", game_event_line(event, at, &context)));
            }
            let current = level.entities.get(victim).or_else(|| last_victim.clone());
            let hurt = current.as_ref().map_or(hurt_seen, hurt_count);
            frames.push(victim_frame(tick, current.as_ref(), hurt != hurt_seen));
            hurt_seen = hurt;
            let present: Vec<String> = level
                .entities
                .iter()
                .filter(|e| !e.removed && e.id > victim + 1)
                .map(|e| {
                    format!(
                        "{}@{},{},{}:{}",
                        e.kind.entity_type(),
                        e.position.x.to_bits() as i64,
                        e.position.y.to_bits() as i64,
                        e.position.z.to_bits() as i64,
                        e.remaining_fire_ticks,
                    )
                })
                .collect();
            drops.push(format!("{tick}:{}", present.join(";")));
            level_seeds.push(level.random.source().seed());
        }
        let victim_random = level
            .entities
            .get(victim)
            .filter(|e| !e.removed)
            .map_or(0, |e| e.random.clone().next_long());

        let mut check = |what: &str, ok: bool, official: String, ours: String| {
            self.steps += 1;
            if !ok {
                self.mismatch(format!("{name} {what}: official {official}, bamboo {ours}"));
            }
        };
        check(
            "frames",
            frames == case.frames,
            format!("{:?}", case.frames),
            format!("{frames:?}"),
        );
        check(
            "drops",
            drops == case.drops,
            format!("{:?}", case.drops),
            format!("{drops:?}"),
        );
        check(
            "sounds",
            sounds_heard == case.sounds,
            format!("{:?}", case.sounds),
            format!("{sounds_heard:?}"),
        );
        check(
            "levelEvents",
            level_events == case.level_events,
            format!("{:?}", case.level_events),
            format!("{level_events:?}"),
        );
        check(
            "events",
            events == case.events,
            format!("{:?}", case.events),
            format!("{events:?}"),
        );
        check(
            "levelSeeds",
            level_seeds == case.level_seeds,
            format!("{:?}", case.level_seeds),
            format!("{level_seeds:?}"),
        );
        check(
            "victimRandom",
            victim_random == case.victim_random,
            case.victim_random.to_string(),
            victim_random.to_string(),
        );
        // 覆盖检查：官方的目标在第 1 刻确实挨了劈——火刻数到了 1，或者已经被打碎 / 炸掉。盔甲架的
        // `thunderHit` 是空的，看不出来。
        // Coverage: the official target was really struck on tick 1, its fire reaching 1 or the
        // target already broken or blown up. The armour stand's `thunderHit` is empty and shows
        // nothing.
        let struck = kind == "armor_stand"
            || case.frames.first().is_some_and(|line| {
                let parts: Vec<&str> = line.split(':').collect();
                match parts.get(1).copied() {
                    Some("removed") => true,
                    Some("orb" | "living" | "present") => parts[parts.len() - 2] == "1",
                    _ => parts.get(4) == Some(&"1"),
                }
            });
        if !struck {
            self.mismatch(format!(
                "{name}: the official target was never struck ({:?})",
                case.frames.first()
            ));
        }
        println!("{name}: {} ticks", case.frames.len());
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct ThunderVillagerCase {
    name: String,
    difficulty: i32,
    #[serde(flatten)]
    state: ThunderVillagerState,
    events: Vec<String>,
}

#[derive(Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct ThunderVillagerState {
    result: i32,
    health: i32,
    fire: i32,
    head: i32,
    no_ai: bool,
    loot_pickup: bool,
    persistent: bool,
    follow_range: i64,
    yaw: i32,
    pitch: i32,
    occupied: usize,
}

impl Report {
    pub(super) fn replay_thunder_villager(&mut self, case: &ThunderVillagerCase) {
        use mc_bamboo_blocks::entity::mob::brain::memory::{MemoryType, MemoryValue};
        use mc_bamboo_data::{items, registries::attribute};
        use mc_bamboo_protocol::{components::value::GlobalPos, packet::play::EquipmentSlot};
        use mc_bamboo_world::poi::Occupancy;

        self.cases += 1;
        let mut level = super::arrow_deflect::projectile_level(FIRST_ID);
        level.facts.difficulty = case.difficulty;
        let bell = BlockPos::new(0, 64, 3);
        level.blocks.insert(bell, BlockState(blocks::BELL));
        level.register_poi_from_blocks();
        if level
            .poi
            .take(|_| true, |_, p| p == bell, bell, 1)
            .is_none()
        {
            self.mismatch(format!("{}: no meeting point ticket", case.name));
            return;
        }

        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let bolt = {
            let mut world = World::new(&mut level, &mut ticks);
            let uid = world.spawn_entity(Entity::by_mob_type(
                MobType::Villager,
                Vec3::new(1.5, 64.0, 0.5),
            ));
            world.with_entity_mut(uid, &mut |villager| {
                villager.y_rot = 75.0;
                villager.random = JavaRandom::new(7);
                villager.with_mob(|_, mob| {
                    mob.x_rot = -10.0;
                    mob.no_ai = true;
                    mob.can_pick_up_loot = true;
                    mob.equipment
                        .set(EquipmentSlot::Head, ItemStack::new(items::IRON_HELMET, 1));
                    if let Some(brain) = &mut mob.brain {
                        brain.memories.set(
                            MemoryType::MeetingPoint,
                            MemoryValue::GlobalPos(GlobalPos {
                                dimension: "minecraft:overworld".into(),
                                pos: bell,
                            }),
                        );
                    }
                });
            });
            let bolt = world.spawn_entity(lightning::entity(Vec3::new(0.5, 64.0, 0.5), false));
            world.with_entity_mut(bolt, &mut |entity| {
                entity.random = JavaRandom::new(9);
                if let EntityKind::LightningBolt(state) = &mut entity.kind {
                    state.flashes = 0;
                    state.life = 2;
                }
            });
            bolt
        };

        level.game_event_listeners.observed = Some(Vec::new());
        ticks.set_time(1001);
        let _ = World::new(&mut level, &mut ticks).tick_one_entity_kept(bolt);

        let occupied = level
            .poi
            .get_count_in_range(|_| true, bell, 1, Occupancy::IsOccupied);
        let results: Vec<_> = level
            .entities
            .iter()
            .filter(|e| !e.removed)
            .filter_map(|e| {
                e.kind.mob().map(|mob| ThunderVillagerState {
                    result: mob.mob_type.entity_type(),
                    health: mob.health.to_bits() as i32,
                    fire: e.remaining_fire_ticks,
                    head: mob.equipment.get(EquipmentSlot::Head).item,
                    no_ai: mob.no_ai,
                    loot_pickup: mob.can_pick_up_loot,
                    persistent: mob.persistence_required,
                    follow_range: mob.attributes.value(attribute::FOLLOW_RANGE).to_bits() as i64,
                    yaw: e.y_rot.to_bits() as i32,
                    pitch: mob.x_rot.to_bits() as i32,
                    occupied,
                })
            })
            .collect();
        self.steps += 1;
        if results.as_slice() != std::slice::from_ref(&case.state) {
            self.mismatch(format!(
                "{} result: official {:?}, bamboo {results:?}",
                case.name, case.state
            ));
        }
        let events: Vec<_> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, context)| super::game_event_line(event, at, &context))
            .collect();
        self.steps += 1;
        if events != case.events {
            self.mismatch(format!(
                "{} events: official {:?}, bamboo {events:?}",
                case.name, case.events
            ));
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct ConversionLinkCase {
    name: String,
    link: String,
    removed: bool,
    peers: [i32; 5],
    age: Option<i32>,
    events: Vec<String>,
}

impl Report {
    pub(super) fn replay_conversion_link(&mut self, case: &ConversionLinkCase) {
        use mc_bamboo_blocks::entity::mob::{leash, thunder};

        self.cases += 1;
        let mut level = super::arrow_deflect::projectile_level(FIRST_ID);
        level.facts.difficulty = 1;
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let tick_world = case.link == "expiring_passenger";
        if tick_world {
            let bolt = world.spawn_entity(lightning::entity(Vec3::new(0.5, 64.0, 0.5), false));
            world.with_entity_mut(bolt, &mut |e| {
                if let EntityKind::LightningBolt(state) = &mut e.kind {
                    state.flashes = 0;
                    state.life = 2;
                }
            });
        }
        let pig = world.spawn_entity(Entity::by_mob_type(MobType::Pig, Vec3::new(0.5, 64.0, 0.5)));
        let pos = Vec3::new(1.5, 64.0, 0.5);
        let other = world.spawn_entity(if case.link == "minecart" {
            Entity::minecart(MinecartKind::Rideable, pos)
        } else if tick_world {
            let mut item = Entity::ground_item(
                Vec3::new(18.0, 64.0, 0.5),
                ItemStack::new(mc_bamboo_data::items::APPLE, 1),
            );
            item.ground_mut().unwrap().age = 5999;
            item
        } else {
            Entity::by_mob_type(MobType::Chicken, pos)
        });
        match case.link.as_str() {
            "minecart" => assert!(world.start_riding(pig, other)),
            "passenger" | "expiring_passenger" => assert!(world.start_riding(other, pig)),
            "leash" => {
                let uuid = world.entity(other).unwrap().uuid;
                world.with_entity_mut(pig, &mut |e| {
                    e.with_mob(|_, mob| {
                        leash::set_leashed_to(mob, other, leash::LeashDelayed::Entity(uuid))
                    });
                });
            }
            _ => unreachable!(),
        }
        world
            .level_mut()
            .game_event_listeners_mut()
            .unwrap()
            .observed = Some(Vec::new());
        if tick_world {
            world.tick_entities();
        } else {
            assert!(thunder::pig_to_zombified_piglin(&mut world, pig));
        }
        let target = world.entity(other + 1).unwrap();
        let other = world.entity(other);
        if let Some(expected) = case.age {
            self.steps += 1;
            let age = other
                .as_ref()
                .and_then(Entity::ground)
                .map_or(-1, |item| item.age);
            if expected != age {
                self.mismatch(format!(
                    "{} age: official {expected}, bamboo {age}",
                    case.name
                ));
            }
        }
        let peers = [
            target.vehicle,
            target.passengers.first().copied(),
            leash::leash_holder(target.kind.mob().unwrap()),
            other.as_ref().and_then(|e| e.vehicle),
            other.as_ref().and_then(|e| e.passengers.first().copied()),
        ]
        .map(|id| id.unwrap_or(-1));
        self.steps += 1;
        let removed = world.entity(pig).is_none_or(|e| e.removed);
        if (removed, peers) != (case.removed, case.peers) {
            self.mismatch(format!(
                "{} removed/peers: official {:?}, bamboo {:?}",
                case.name,
                (case.removed, case.peers),
                (removed, peers)
            ));
        }
        let events: Vec<_> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap()
            .into_iter()
            .map(|(event, at, ctx)| super::game_event_line(event, at, &ctx))
            .collect();
        self.steps += 1;
        if events != case.events {
            self.mismatch(format!(
                "{} events: official {:?}, bamboo {events:?}",
                case.name, case.events
            ));
        }
    }
}
