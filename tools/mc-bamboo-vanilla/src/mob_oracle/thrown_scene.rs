//! 投掷药水一族的对拍：逐刻场景（喷溅伤害药水、滞留毒药水的云、附魔之瓶的经验球、喷溅水瓶、
//! 带效果的苦力怕留云、雪球打标靶、箭按木按钮），玩家扔药水 / 附魔之瓶的那一下，以及发射器射出
//! 投掷药水、附魔之瓶、雪球、火焰弹和风弹的那一下。
//!
//! Thrown-potion oracles: tick-by-tick scenes (a harming splash, a lingering poison cloud, a
//! bottle o' enchanting's orbs, a splash water bottle, a creeper leaving a cloud, a snowball on
//! a target, an arrow pressing a wooden button), the moment a player throws a potion or bottle,
//! and the moment a dispenser fires potions, bottles, snowballs, fire charges and wind charges.

use std::collections::BTreeMap;

use mc_bamboo_blocks::{
    BlockState, BlockTicks, Effect, World,
    entity::{
        Entity, EntityKind, JavaRandom,
        mob::{MobType, effects::EffectInstance, living},
        splash_potion::SplashShot,
        thrown_egg::{EggShot, ThrowableKind},
    },
};
use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{
    items,
    registries::{data_component_type as kinds, mob_effect, potion},
};
use mc_bamboo_protocol::{
    components::{ComponentPatch, ComponentValue, PatchEntry},
    item::ItemStack,
};
use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ThrownSceneCase {
    name: String,
    first_id: i32,
    start_time: i64,
    blocks: Vec<[i32; 4]>,
    /// `[种类, x, y, z, dx, dy, dz, 种子, 参数]`，见 Java 侧。
    spawns: Vec<[f64; 9]>,
    watched: Vec<[i32; 3]>,
    frames: Vec<ThrownFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct ThrownFrame {
    /// `[ID, 种类, 已移除, x, y, z, 血量位, 着火刻数, 云半径位, 云时长, 云等待, 球值, 球数]`。
    entities: Vec<[i64; 13]>,
    /// `[ID, 效果, 时长, 等级]`：生物身上的效果和云的自定义效果。
    effects: Vec<[i64; 4]>,
    blocks: Vec<u32>,
    events: Vec<[i32; 5]>,
    seed: i64,
}

/// 玩家扔药水 / 附魔之瓶的那一下。
///
/// One potion / bottle throw by a player.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PotionThrowCase {
    name: String,
    yaw: i32,
    pitch: i32,
    moving: bool,
    creative: bool,
    bottle: bool,
    lingering: bool,
    motion: [i64; 8],
    seed: i64,
    entity_type: i32,
    left: i32,
    level_seed: i64,
    item_used: Vec<(i32, i32)>,
}

/// 发射器射出的那一下。
///
/// One dispenser shot.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PotionDispenseCase {
    name: String,
    up: bool,
    motion: [i64; 8],
    seed: i64,
    entity_type: i32,
    left: i32,
    level_seed: i64,
}

/// 带基础药水的一瓶药。
///
/// One bottle with a base potion.
fn potion_stack(item: i32, id: i32, count: i32) -> ItemStack {
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::POTION_CONTENTS,
        PatchEntry::Set(ComponentValue::PotionContents {
            potion: Some(id),
            custom_color: None,
            custom_effects: Vec::new(),
            custom_name: None,
        }),
    );
    let mut stack = ItemStack::new(item, count);
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    stack
}

impl ThrownSceneCase {
    fn level(&self) -> MobLevel {
        let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
        if self.name == "thrown_creeper_cloud" {
            rules.mob_griefing = false;
        }
        MobLevel {
            raid: None,
            blocks: self
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules,
            facts: ZombieFacts {
                difficulty: 2,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(self.first_id),
            players: Vec::new(),
            game: None,
            inhabited: HashMap::new(),
            mob_teams: HashMap::new(),
            wrong_was_hurt: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
            short_hunger: false,
            ignore_bed_monsters: false,
        }
    }
}

/// 照 Java 侧的构造：`snapTo(x, y, z, 0, 0)`、`setDeltaMovement`、场景种子。
///
/// Mirrors the Java construction: `snapTo(x, y, z, 0, 0)`, `setDeltaMovement` and the scene
/// seed.
fn spawn(world: &mut World<'_>, spawn: &[f64; 9]) -> i32 {
    let position = Vec3::new(spawn[1], spawn[2], spawn[3]);
    let delta = Vec3::new(spawn[4], spawn[5], spawn[6]);
    let throwable = |item: ItemStack, projectile: ThrowableKind| {
        Entity::thrown_egg(&EggShot {
            position,
            direction: delta,
            power: 0.0,
            uncertainty: 0.0,
            projectile,
            source_movement: None,
            owner: None,
            owner_uuid: None,
            item,
        })
    };
    let entity = match spawn[0] as i32 {
        0 => Entity::by_mob_type(MobType::Cow, position),
        1 => Entity::by_mob_type(MobType::Zombie, position),
        2 => Entity::by_mob_type(MobType::Enderman, position),
        3 => Entity::by_mob_type(MobType::SnowGolem, position),
        4 => Entity::by_mob_type(MobType::Axolotl, position),
        5 => Entity::by_mob_type(MobType::Creeper, position),
        6 => {
            let item = match spawn[8] as i32 {
                1 => potion_stack(items::LINGERING_POTION, potion::POISON, 1),
                2 => potion_stack(items::SPLASH_POTION, potion::WATER, 1),
                _ => potion_stack(items::SPLASH_POTION, potion::HARMING, 1),
            };
            Entity::thrown_splash_potion(&SplashShot {
                position,
                direction: delta,
                power: 0.0,
                uncertainty: 0.0,
                source_movement: None,
                owner: None,
                owner_uuid: None,
                item,
            })
        }
        7 => throwable(
            ItemStack::new(items::EXPERIENCE_BOTTLE, 1),
            ThrowableKind::ExperienceBottle,
        ),
        8 => throwable(ItemStack::new(items::SNOWBALL, 1), ThrowableKind::Snowball),
        10 => Entity::ground_item_with_delta(position, ItemStack::new(items::STICK, 1), delta),
        11 => throwable(
            ItemStack::new(items::ENDER_PEARL, 1),
            ThrowableKind::EnderPearl,
        ),
        12 => Entity::by_mob_type(MobType::ArmorStand, position),
        13 => Entity::by_mob_type(MobType::Blaze, position),
        14 => Entity::by_mob_type(MobType::Strider, position),
        _ => Entity::arrow(position),
    };
    let id = world.spawn_entity(entity);
    let (kind, parameter, seed) = (spawn[0] as i32, spawn[8] as i32, spawn[7] as i64);
    world.with_entity_mut(id, &mut |entity| {
        entity.random = JavaRandom::new(seed);
        entity.position = position;
        entity.old_position = position;
        entity.delta = delta;
        entity.y_rot = 0.0;
        if kind == 1 && parameter == 1 {
            entity.remaining_fire_ticks = 100;
        }
        match &mut entity.kind {
            EntityKind::Arrow(arrow) => arrow.pitch = 0.0,
            EntityKind::Egg(egg) => egg.x_rot = 0.0,
            EntityKind::SplashPotion(potion) => potion.x_rot = 0.0,
            // 盔甲架在官方不是 `Mob`，不设 `NoAI`。
            // An armor stand is no `Mob` in vanilla, so it keeps its AI flag.
            EntityKind::Mob(mob) if kind == 12 => mob.x_rot = 0.0,
            EntityKind::Mob(mob) => {
                mob.no_ai = true;
                mob.persistence_required = true;
                mob.x_rot = 0.0;
                if kind == 1 && parameter == 0 {
                    mob.health = 10.0;
                }
                if mob.mob_type == MobType::Axolotl {
                    mob.air_supply = 1000;
                }
                if mob.mob_type == MobType::Creeper {
                    living::add_effect(
                        mob,
                        EffectInstance::with_amplifier(mob_effect::POISON, 400, 1),
                    );
                    mob.creeper.ignited = true;
                }
            }
            _ => {}
        }
    });
    id
}

/// 一个实体这一刻的那一行，和 Java 侧同样的列。
///
/// One entity's row this tick, with the Java columns.
fn row(entity: &Entity) -> [i64; 13] {
    let health = entity
        .kind
        .mob()
        .map_or(0, |mob| i64::from(mob.health.to_bits() as i32));
    let (radius, duration, waiting) = match &entity.kind {
        EntityKind::AreaEffectCloud(cloud) => (
            i64::from(cloud.radius.to_bits() as i32),
            i64::from(cloud.duration),
            i64::from(cloud.waiting),
        ),
        _ => (0, 0, 0),
    };
    let (value, count) = match &entity.kind {
        EntityKind::ExperienceOrb(orb) => (i64::from(orb.value), i64::from(orb.count)),
        _ => (0, 0),
    };
    [
        i64::from(entity.id),
        i64::from(entity.kind.entity_type()),
        0,
        entity.position.x.to_bits() as i64,
        entity.position.y.to_bits() as i64,
        entity.position.z.to_bits() as i64,
        health,
        i64::from(entity.remaining_fire_ticks),
        radius,
        duration,
        waiting,
        value,
        count,
    ]
}

fn effect_rows(entity: &Entity) -> Vec<[i64; 4]> {
    let id = i64::from(entity.id);
    match &entity.kind {
        EntityKind::Mob(mob) => mob
            .effects
            .iter()
            .map(|effect| {
                [
                    id,
                    i64::from(effect.effect),
                    i64::from(effect.duration),
                    i64::from(effect.amplifier),
                ]
            })
            .collect(),
        EntityKind::AreaEffectCloud(cloud) => cloud
            .custom_effects
            .iter()
            .map(|effect| {
                [
                    id,
                    i64::from(effect.effect),
                    i64::from(effect.details.duration),
                    i64::from(effect.details.amplifier),
                ]
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn level_events(effects: &[Effect]) -> Vec<[i32; 5]> {
    effects
        .iter()
        .filter_map(|effect| match *effect {
            Effect::LevelEvent {
                event, pos, data, ..
            } => Some([event, pos.x, pos.y, pos.z, data]),
            _ => None,
        })
        .collect()
}

impl Report {
    pub(super) fn replay_thrown_scene(&mut self, case: &ThrownSceneCase) {
        self.cases += 1;
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(case.start_time);
        let mut known: BTreeMap<i32, i32> = BTreeMap::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            for entry in &case.spawns {
                let id = spawn(&mut world, entry);
                if let Some(entity) = world.entity(id) {
                    known.insert(id, entity.kind.entity_type());
                }
            }
            let _ = world.drain_effects();
        }
        let watched: Vec<BlockPos> = case
            .watched
            .iter()
            .map(|&[x, y, z]| BlockPos::new(x, y, z))
            .collect();
        for (tick, expected) in case.frames.iter().enumerate() {
            let now = case.start_time + tick as i64;
            ticks.set_time(now);
            let mut effects = Vec::new();
            if tick > 0 {
                let outcome = mc_bamboo_blocks::run_due_ticks(&mut level, &mut ticks, now);
                effects.extend(outcome.effects);
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                effects.extend(world.drain_effects());
            }
            let world = World::new(&mut level, &mut ticks);
            for id in world.entity_ids() {
                if let Some(entity) = world.entity(id) {
                    known.entry(id).or_insert(entity.kind.entity_type());
                }
            }
            let mut rows = Vec::new();
            let mut effect_list = Vec::new();
            for (&id, &kind) in &known {
                match world.entity(id).filter(|entity| !entity.removed) {
                    Some(entity) => {
                        rows.push(row(&entity));
                        effect_list.extend(effect_rows(&entity));
                    }
                    None => rows.push([
                        i64::from(id),
                        i64::from(kind),
                        1,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                        0,
                    ]),
                }
            }
            effect_list.sort_unstable();
            let mut expected_effects = expected.effects.clone();
            expected_effects.sort_unstable();
            let ours = ThrownFrame {
                entities: rows,
                effects: effect_list,
                blocks: watched
                    .iter()
                    .map(|&pos| world.block_state(pos).0)
                    .collect(),
                events: level_events(&effects),
                seed: level.random.source().seed(),
            };
            let theirs = ThrownFrame {
                effects: expected_effects,
                entities: expected.entities.clone(),
                blocks: expected.blocks.clone(),
                events: expected.events.clone(),
                seed: expected.seed,
            };
            if ours != theirs {
                self.mismatch(format!(
                    "{} tick {tick}: official {theirs:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
        self.check_thrown_coverage(case);
        println!("{}: {} ticks", case.name, case.frames.len());
    }

    /// 覆盖检查：官方那一侧真的走到了这个场景要测的东西。
    ///
    /// Coverage: the official side really reached what the scene is about.
    fn check_thrown_coverage(&mut self, case: &ThrownSceneCase) {
        let cloud = mc_bamboo_data::registries::entity_type::AREA_EFFECT_CLOUD;
        let orb = mc_bamboo_data::registries::entity_type::EXPERIENCE_ORB;
        let saw_type = |kind: i32| {
            case.frames.iter().any(|frame| {
                frame
                    .entities
                    .iter()
                    .any(|row| row[1] == i64::from(kind) && row[2] == 0)
            })
        };
        let effects_seen = case.frames.iter().any(|frame| !frame.effects.is_empty());
        let blocks_changed = case
            .frames
            .iter()
            .any(|frame| frame.blocks != case.frames[0].blocks);
        // 第 `index` 个场景实体的血量（原始位）有没有变过。
        // Whether the health bits of the `index`-th scene entity ever changed.
        let health_changed = |index: usize| {
            let id = i64::from(case.first_id) + index as i64;
            let healths: Vec<i64> = case
                .frames
                .iter()
                .filter_map(|frame| frame.entities.iter().find(|row| row[0] == id))
                .filter(|row| row[2] == 0)
                .map(|row| row[6])
                .collect();
            healths.windows(2).any(|pair| pair[0] != pair[1])
        };
        let fire_out = |index: usize| {
            let id = i64::from(case.first_id) + index as i64;
            case.frames.last().is_some_and(|frame| {
                frame
                    .entities
                    .iter()
                    .any(|row| row[0] == id && row[2] == 0 && row[7] <= 0)
            })
        };
        let ok = match case.name.as_str() {
            "thrown_splash_harming" => health_changed(0) && health_changed(1),
            "thrown_lingering_poison" => saw_type(cloud) && effects_seen && health_changed(0),
            "thrown_creeper_cloud" => saw_type(cloud) && effects_seen,
            "thrown_water_bottle" => blocks_changed && health_changed(0) && fire_out(1),
            "thrown_water_sensitive" => {
                health_changed(0) && health_changed(1) && !(2..5).any(health_changed)
            }
            "thrown_experience_bottle" => saw_type(orb),
            "thrown_snowball_target" | "thrown_arrow_button" => blocks_changed,
            _ => true,
        };
        if !ok {
            self.mismatch(format!(
                "{}: the official scene never reached what it is meant to test",
                case.name
            ));
        }
    }

    pub(super) fn replay_potion_throw(&mut self, case: &PotionThrowCase) {
        self.cases += 1;
        let movement = case.moving.then(|| Vec3::new(0.125, -0.25, 0.0625));
        let stack = if case.bottle {
            ItemStack::new(items::EXPERIENCE_BOTTLE, 3)
        } else if case.lingering {
            potion_stack(items::LINGERING_POTION, potion::REGENERATION, 3)
        } else {
            potion_stack(items::SPLASH_POTION, potion::REGENERATION, 3)
        };
        let Some(ours) = mc_bamboo_game::player_potion::replay_throw(
            stack,
            f32::from_bits(case.yaw as u32),
            f32::from_bits(case.pitch as u32),
            movement,
            case.creative,
        ) else {
            self.mismatch(format!("{}: bamboo threw nothing", case.name));
            return;
        };
        let theirs = mc_bamboo_game::player_potion::ReplayPotionThrow {
            motion: case.motion,
            seed: case.seed,
            entity_type: case.entity_type,
            left: case.left,
            level_seed: case.level_seed,
            item_used: case.item_used.clone(),
        };
        if ours != theirs {
            self.mismatch(format!(
                "{}: official {theirs:?}, bamboo {ours:?}",
                case.name
            ));
        }
        self.steps += 1;
        println!("{}: thrown, {} left", case.name, ours.left);
    }

    pub(super) fn replay_potion_dispense(&mut self, case: &PotionDispenseCase) {
        self.cases += 1;
        self.steps += 1;
        let mut level = ThrownSceneCase {
            name: case.name.clone(),
            first_id: 1 << 24,
            start_time: 1000,
            blocks: Vec::new(),
            spawns: Vec::new(),
            watched: Vec::new(),
            frames: Vec::new(),
        }
        .level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let facing = if case.up {
            Direction::Up
        } else {
            Direction::East
        };
        let stack = match case.name.as_str() {
            name if name.starts_with("thrown_dispense_splash") => {
                potion_stack(items::SPLASH_POTION, potion::SWIFTNESS, 3)
            }
            name if name.starts_with("thrown_dispense_lingering") => {
                potion_stack(items::LINGERING_POTION, potion::POISON, 3)
            }
            name if name.starts_with("thrown_dispense_bottle") => {
                ItemStack::new(items::EXPERIENCE_BOTTLE, 3)
            }
            name if name.starts_with("thrown_dispense_snowball") => {
                ItemStack::new(items::SNOWBALL, 3)
            }
            name if name.starts_with("thrown_dispense_fire_charge") => {
                ItemStack::new(items::FIRE_CHARGE, 3)
            }
            _ => ItemStack::new(items::WIND_CHARGE, 3),
        };
        let left = mc_bamboo_blocks::dispense::dispense_arrow_at(
            &mut World::new(&mut level, &mut ticks),
            BlockPos::new(0, 64, 0),
            facing,
            stack,
        );
        let shots: Vec<_> = level
            .entities
            .iter()
            .filter_map(|entity| {
                let pitch = match &entity.kind {
                    EntityKind::Egg(egg) => egg.x_rot,
                    EntityKind::SplashPotion(potion) => potion.x_rot,
                    EntityKind::SmallFireball(fireball) => fireball.pitch,
                    EntityKind::WindCharge(charge) => charge.pitch,
                    _ => return None,
                };
                Some((
                    super::egg::projectile_motion(&entity, pitch),
                    entity.random.state(),
                    entity.kind.entity_type(),
                ))
            })
            .collect();
        let ours = (shots, left.count, level.random.source().seed());
        let theirs = (
            vec![(case.motion, case.seed, case.entity_type)],
            case.left,
            case.level_seed,
        );
        if ours != theirs {
            self.mismatch(format!(
                "{}: official {theirs:?}, bamboo {ours:?}",
                case.name
            ));
        }
        println!("{}: dispensed, {} left", case.name, left.count);
    }
}
