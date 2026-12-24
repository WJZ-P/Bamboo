//! 嘎吱之心被炸、移动中的活塞被炸/破坏、以及同根爆炸 `spawnAfterBreak` 经验的官方对拍。
//!
//! Official oracle for creaking heart explosions (protector teardown, events, sounds, XP),
//! moving piston drops (blast and destroy), and same-root explosion `spawnAfterBreak` XP.

use std::collections::HashMap;

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockState, BlockTicks, EntityStore, LevelRandom, World,
    behaviour::{machines::PistonMoving, misc::creaking_heart_entity::CreakingHeartEntity},
    entity::{
        Entity, EntityKind,
        ctx::PlayerView,
        mob::{MobEvent, MobType},
    },
    state::{AXIS, CREAKING_HEART_STATE, CreakingHeartState, EXTENDED, FACING, NATURAL},
};
use mc_bamboo_core::{Axis, BlockPos, Direction, Vec3};
use mc_bamboo_data::blocks;
use serde::Deserialize;

use super::*;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct XpOrbSnapshot {
    value: i32,
    count: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CreakingHeartBlastCase {
    name: String,
    heart_air: bool,
    present_after_blast: bool,
    tearing_after_blast: bool,
    health_after_blast_bits: i32,
    removed_at_tick: i32,
    creaking_events: Vec<i32>,
    creaking_sounds: Vec<String>,
    xp_orbs: Vec<XpOrbSnapshot>,
    items: Vec<String>,
    level_seed: i64,
}

#[derive(Debug, PartialEq)]
struct CreakingHeartBlastOutcome {
    heart_air: bool,
    present_after_blast: bool,
    tearing_after_blast: bool,
    health_after_blast_bits: i32,
    removed_at_tick: i32,
    creaking_events: Vec<i32>,
    creaking_sounds: Vec<String>,
    xp_values: Vec<i32>,
    items: Vec<String>,
    level_seed: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MovingPistonDropCase {
    name: String,
    pos_air: bool,
    base_air: bool,
    primed_tnt_spawned: bool,
    xp_total: i32,
    items: Vec<String>,
    level_seed: i64,
}

#[derive(Debug, PartialEq)]
struct MovingPistonDropOutcome {
    pos_air: bool,
    base_air: bool,
    primed_tnt_spawned: bool,
    xp_total: i32,
    items: Vec<String>,
    level_seed: i64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BlastSpawnAfterBreakCase {
    name: String,
    xp_orbs: Vec<XpOrbSnapshot>,
    level_seed: i64,
}

#[derive(Debug, PartialEq)]
struct BlastSpawnAfterBreakOutcome {
    xp_values: Vec<i32>,
    level_seed: i64,
}

/// 同一次爆炸里多种实体的官方结果，见 `MobOracle.playBlastMixed`。实体状态是
/// `[还在, 额外的整数..., dx, dy, dz 的位]`。
///
/// The official outcome of several kinds in one blast; see `MobOracle.playBlastMixed`. Entity
/// states are `[alive, extra ints..., dx, dy, dz bits]`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BlastMixedCase {
    name: String,
    blocks: Vec<[i32; 4]>,
    cow: Vec<i64>,
    painting: Vec<i64>,
    boat: Vec<i64>,
    item: Vec<i64>,
    drops: Vec<i32>,
    events: Vec<String>,
}

/// `[还在, 额外的整数..., dx, dy, dz 的位]`，和 Java 侧 `blastMixedState` 一样：离表的实体
/// 速度记 0。
///
/// `[alive, extra ints..., dx, dy, dz bits]` like the Java `blastMixedState`: an entity that
/// left the table reports zero velocity.
fn blast_mixed_state(entity: Option<&Entity>, extra: impl Fn(&Entity) -> Vec<i64>) -> Vec<i64> {
    let alive = entity.filter(|entity| !entity.removed);
    let mut out = vec![i64::from(alive.is_some())];
    match alive {
        Some(entity) => {
            out.extend(extra(entity));
            out.extend(
                [entity.delta.x, entity.delta.y, entity.delta.z]
                    .map(|value| value.to_bits() as i64),
            );
        }
        // 离表的实体读不到额外字段，调用方按官方的长度补 0。
        // A departed entity has no extra fields to read; the caller pads to the official length.
        None => out.extend([0, 0, 0]),
    }
    out
}

fn blaster_player(creative: bool, spectator: bool) -> PlayerView {
    let game_mode = if creative {
        1
    } else if spectator {
        3
    } else {
        0
    };
    PlayerView {
        main_arm_right: true,
        fall_flying: false,
        shoulder_left: None,
        shoulder_right: None,
        uuid: Some(((1_u128 << 64) | 2_u128).to_be_bytes()),
        // 玩家的编号都小于 `FIRST_ENTITY_ID`。 / Player ids are below `FIRST_ENTITY_ID`.
        uid: 1024,
        yaw: 0.0,
        pitch: 0.0,
        position: Vec3::new(20.5, 61.0, 20.5),
        delta: Vec3::default(),
        width: 0.6,
        height: 1.8,
        eye_height: 1.62,
        health: 20.0,
        look_direction: Vec3::view_vector(0.0, 0.0),
        gaze_disguise: false,
        piglin_safe_armor: false,
        alive: true,
        spectator,
        game_mode,
        mining_fatigue: None,
        creative,
        flying: false,
        explosion_knockback_resistance: 0.0,
        sneaking: false,
        sprinting: false,
        swimming: false,
        invisible: false,
        armor_cover: 0.0,
        main_hand: 0,
        off_hand: 0,
        combat: Default::default(),
        effects: Default::default(),
        team: None,
    }
}

fn empty_level(
    blocks: HashMap<BlockPos, BlockState>,
    player: PlayerView,
    block_drops: bool,
) -> MobLevel {
    let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
    rules.block_drops = block_drops;
    MobLevel {
        raid: None,
        blocks,
        random: LevelRandom::new(1),
        loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
        looting: Vec::new(),
        rules,
        facts: ZombieFacts {
            difficulty: 2,
            clock: 12600,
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
        entities: EntityStore::with_next_id(1 << 24),
        players: vec![player],
        game: None,
        wrong_was_hurt: false,
        containers: Default::default(),
        container_open_counts: Default::default(),
        explosion_break: 0,
        shoulder: Default::default(),
        inhabited: HashMap::new(),
        mob_teams: HashMap::new(),
        short_hunger: false,
        ignore_bed_monsters: false,
    }
}

/// 把 `(value, count)` 展平成按 `ExperienceOrb.award` 拆分出的每颗经验值，避免
/// `tryMergeToExisting` 按 `Entity.ENTITY_COUNTER % 40` 合并与否受测试顺序影响；
/// 每次 `nextInt(40)` 的取数仍由 `level_seed` 逐位校验。
///
/// Flatten `(value, count)` into individual awarded orb values so `tryMergeToExisting`'s
/// `Entity.ENTITY_COUNTER % 40` merge decision cannot vary with scene ordering; every
/// `nextInt(40)` draw is still verified bit-for-bit by `level_seed`.
fn expand_xp_orbs(orbs: &[XpOrbSnapshot]) -> Vec<i32> {
    let mut out = Vec::new();
    for orb in orbs {
        for _ in 0..orb.count.max(0) {
            out.push(orb.value);
        }
    }
    out
}

fn collect_xp_values(level: &MobLevel) -> Vec<i32> {
    let mut out = Vec::new();
    for entity in level.entities.iter().filter(|e| !e.removed) {
        if let EntityKind::ExperienceOrb(orb) = &entity.kind {
            for _ in 0..orb.count.max(0) {
                out.push(orb.value);
            }
        }
    }
    out
}

fn collect_items(level: &MobLevel) -> Vec<String> {
    level
        .entities
        .iter()
        .filter_map(|e| {
            e.ground().map(|ground| {
                let name = mc_bamboo_data::items::ITEMS
                    .get(ground.stack.item as usize)
                    .map_or("unknown", |item| item.name);
                format!("{name}x{}", ground.stack.count)
            })
        })
        .collect()
}

fn drain_creaking_events(
    level: &mut MobLevel,
    creaking_id: Option<i32>,
    events_out: &mut Vec<i32>,
    sounds_out: &mut Vec<String>,
) {
    let Some(id) = creaking_id else {
        return;
    };
    for (uid, events) in level.entities.take_mob_events() {
        if uid != id {
            continue;
        }
        for event in events {
            match event {
                MobEvent::Death => events_out.push(3),
                MobEvent::EntityEvent { event } => events_out.push(i32::from(event)),
                MobEvent::Sound { sound, .. }
                    if sound.starts_with("minecraft:entity.creaking.") =>
                {
                    sounds_out.push(sound.to_owned());
                }
                _ => {}
            }
        }
    }
}

impl Report {
    pub(super) fn replay_creaking_heart_blast(&mut self, case: &CreakingHeartBlastCase) {
        self.cases += 1;
        self.steps += 1;

        let has_protector = case.name != "creaking_heart_blast_tnt_player_no_protector";
        let natural = case.name != "creaking_heart_blast_tnt_non_natural";
        let player_owner = case.name != "creaking_heart_blast_tnt_no_owner_protector"
            && case.name != "creaking_heart_blast_tnt_no_owner_near_protector";
        let creative = case.name == "creaking_heart_blast_tnt_creative_owner";
        let spectator = case.name == "creaking_heart_blast_tnt_spectator_owner";
        let block_drops = case.name != "creaking_heart_blast_tnt_no_block_drops";
        let wind_charge = case.name == "creaking_heart_blast_wind_charge";
        let near_protector = case.name == "creaking_heart_blast_tnt_player_near_protector"
            || case.name == "creaking_heart_blast_tnt_no_owner_near_protector";

        let heart_pos = BlockPos::new(0, 62, 0);
        let mut map = HashMap::new();
        for x in -14..=14 {
            for z in -14..=14 {
                map.insert(BlockPos::new(x, 60, z), BlockState(blocks::BEDROCK));
            }
        }
        let log_state = BlockState(blocks::PALE_OAK_LOG).with(AXIS, Axis::Y);
        map.insert(heart_pos.below(), log_state);
        map.insert(heart_pos.above(), log_state);
        let heart_state = BlockState(blocks::CREAKING_HEART)
            .with(AXIS, Axis::Y)
            .with(CREAKING_HEART_STATE, CreakingHeartState::Awake)
            .with(NATURAL, natural);
        map.insert(heart_pos, heart_state);

        let player = blaster_player(creative, spectator);
        let player_uid = player.uid;
        let mut level = empty_level(map, player, block_drops);
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let mut heart = CreakingHeartEntity::new(heart_pos);
        let creaking_id = if has_protector {
            let cx_pos = if near_protector { 2.5 } else { 10.5 };
            let mut entity = Entity::by_mob_type(MobType::Creaking, Vec3::new(cx_pos, 61.0, 0.5));
            entity.id = (1 << 24) + 10;
            entity.random = JavaRandom::new(0x5EED_5EED);
            entity.set_uuid(1_u128.to_be_bytes());
            entity.with_mob(|_, mob| {
                mob.no_ai = true;
                mc_bamboo_blocks::entity::mob::creaking::bind(mob, heart_pos);
            });
            heart.set_creaking_info([0, 0, 0, 1], false);
            assert!(level.entities.admit_row(entity.split()));
            let _ = level.entities.take_spawn_snapshots();
            Some((1 << 24) + 10)
        } else {
            None
        };
        level.block_entities.insert(Box::new(heart));

        {
            let mut world = World::new(&mut level, &mut ticks);
            if wind_charge {
                let variant = mc_bamboo_blocks::entity::wind_charge::WindChargeVariant::Player;
                let wind_center = Vec3::new(0.5, 62.5, -0.5);
                world.explode_wind_charge(
                    wind_center,
                    variant.radius(),
                    variant.knockback(),
                    (1 << 24) + 60,
                    variant.entity_type(),
                    true,
                    variant.style(),
                    true,
                );
            } else {
                let center = Vec3::new(0.5, 62.0 + f64::from(0.98_f32) * 0.0625, -1.5);
                let mut tnt = Entity::primed_tnt(Vec3::new(0.5, 62.0, -1.5), 0.0);
                tnt.id = (1 << 24) + 60;
                let tnt_pub = tnt.split().public;
                world.explode_tnt(
                    center,
                    4.0,
                    Box::new(tnt_pub),
                    player_owner.then_some(player_uid),
                );
            }
        }

        let heart_air = level
            .blocks
            .get(&heart_pos)
            .copied()
            .unwrap_or(BlockState::AIR)
            .is_air();
        let seed_after_blast = level.random.source().seed();

        let mut creaking_events = Vec::new();
        let mut creaking_sounds = Vec::new();
        drain_creaking_events(
            &mut level,
            creaking_id,
            &mut creaking_events,
            &mut creaking_sounds,
        );

        let (present_after_blast, tearing_after_blast, health_after_blast_bits) =
            if let Some(id) = creaking_id {
                match level.entities.get(id) {
                    Some(entity) if !entity.removed => {
                        let mob = entity.kind.mob().expect("creaking is a mob");
                        (true, mob.creaking.tearing_down, mob.health.to_bits() as i32)
                    }
                    Some(entity) => {
                        let mob = entity.kind.mob().expect("creaking is a mob");
                        (false, false, mob.health.to_bits() as i32)
                    }
                    None => (false, false, 0),
                }
            } else {
                (false, false, 0)
            };

        let mut removed_at_tick = -1;
        if let Some(id) = creaking_id {
            let alive_now = level.entities.get(id).is_some_and(|e| !e.removed);
            if !alive_now {
                removed_at_tick = 0;
            } else {
                for t in 1..=50 {
                    ticks.set_time(1000 + t as i64);
                    {
                        let mut world = World::new(&mut level, &mut ticks);
                        world.tick_entities();
                    }
                    drain_creaking_events(
                        &mut level,
                        creaking_id,
                        &mut creaking_events,
                        &mut creaking_sounds,
                    );
                    if level.entities.get(id).is_none_or(|e| e.removed) {
                        removed_at_tick = t;
                        break;
                    }
                }
            }
        }

        let expected = CreakingHeartBlastOutcome {
            heart_air: case.heart_air,
            present_after_blast: case.present_after_blast,
            tearing_after_blast: case.tearing_after_blast,
            health_after_blast_bits: case.health_after_blast_bits,
            removed_at_tick: case.removed_at_tick,
            creaking_events: case.creaking_events.clone(),
            creaking_sounds: case.creaking_sounds.clone(),
            xp_values: expand_xp_orbs(&case.xp_orbs),
            items: case.items.clone(),
            level_seed: case.level_seed,
        };
        let ours = CreakingHeartBlastOutcome {
            heart_air,
            present_after_blast,
            tearing_after_blast,
            health_after_blast_bits,
            removed_at_tick,
            creaking_events,
            creaking_sounds,
            xp_values: collect_xp_values(&level),
            items: collect_items(&level),
            level_seed: seed_after_blast,
        };
        if ours != expected {
            self.mismatch(format!(
                "{}: official {expected:?}, bamboo {ours:?}",
                case.name
            ));
        }
    }

    pub(super) fn replay_moving_piston_drop(&mut self, case: &MovingPistonDropCase) {
        self.cases += 1;
        self.steps += 1;

        let moving_pos = BlockPos::new(0, 62, 0);
        let base_pos = BlockPos::new(-1, 62, 0);
        let mut map = HashMap::new();
        for x in -8..=8 {
            for z in -8..=8 {
                map.insert(BlockPos::new(x, 61, z), BlockState(blocks::BEDROCK));
            }
        }

        let (moved_state, extending, is_source) = match case.name.as_str() {
            "moving_piston_blast_stone"
            | "moving_piston_blast_creeper_decay"
            | "moving_piston_destroy_block"
            | "moving_piston_player_destroy" => (BlockState(blocks::STONE), true, false),
            "moving_piston_blast_diamond_ore_player_tnt" => {
                (BlockState(blocks::DIAMOND_ORE), true, false)
            }
            "moving_piston_blast_tnt_block" => (BlockState(blocks::TNT), true, false),
            "moving_piston_blast_piston_head" => (
                BlockState(blocks::PISTON_HEAD).with(FACING, Direction::East),
                true,
                true,
            ),
            "moving_piston_blast_retracting_base" => (
                BlockState(blocks::PISTON).with(FACING, Direction::East),
                false,
                true,
            ),
            other => panic!("unknown moving_piston case {other}"),
        };

        let moving_state = BlockState(blocks::MOVING_PISTON).with(FACING, Direction::East);
        map.insert(moving_pos, moving_state);
        if case.name == "moving_piston_player_destroy" {
            map.insert(
                base_pos,
                BlockState(blocks::PISTON)
                    .with(FACING, Direction::East)
                    .with(EXTENDED, true),
            );
        }

        let player = blaster_player(false, false);
        let player_uid = player.uid;
        let mut level = empty_level(map, player, true);
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let moving_be = PistonMoving::from_facts(
            moving_pos,
            moved_state,
            Direction::East.id() as u8,
            extending,
            is_source,
            0.0_f32.to_bits(),
            0.0_f32.to_bits(),
        );
        level.block_entities.insert(Box::new(moving_be));

        let center = Vec3::new(0.5, 62.0 + f64::from(0.98_f32) * 0.0625, -1.5);
        {
            let mut world = World::new(&mut level, &mut ticks);
            match case.name.as_str() {
                "moving_piston_blast_stone"
                | "moving_piston_blast_tnt_block"
                | "moving_piston_blast_piston_head"
                | "moving_piston_blast_retracting_base" => {
                    let mut tnt = Entity::primed_tnt(Vec3::new(0.5, 62.0, -1.5), 0.0);
                    tnt.id = (1 << 24) + 60;
                    world.explode_tnt(center, 4.0, Box::new(tnt.split().public), None);
                }
                "moving_piston_blast_diamond_ore_player_tnt" => {
                    let mut tnt = Entity::primed_tnt(Vec3::new(0.5, 62.0, -1.5), 0.0);
                    tnt.id = (1 << 24) + 60;
                    world.explode_tnt(center, 4.0, Box::new(tnt.split().public), Some(player_uid));
                }
                "moving_piston_blast_creeper_decay" => {
                    let mut creeper = Entity::by_mob_type(MobType::Creeper, center);
                    creeper.id = (1 << 24) + 60;
                    let pub_creeper = creeper.split().public;
                    world.explode_mob_for_oracle(&pub_creeper, center, 3.0);
                }
                "moving_piston_destroy_block" => {
                    world.destroy_block(moving_pos, true, mc_bamboo_blocks::world::UPDATE_LIMIT);
                }
                "moving_piston_player_destroy" => {
                    let actor = mc_bamboo_blocks::Actor {
                        uid: player_uid,
                        uuid: ((1_u128 << 64) | 2_u128).to_be_bytes(),
                        position: Vec3::new(20.5, 62.0, 20.5),
                        yaw: 0.0,
                        head_yaw: 0.0,
                        pitch: 0.0,
                        secondary_use: false,
                        main_hand: mc_bamboo_data::items::DIAMOND_PICKAXE,
                        off_hand: 0,
                        eye_height: 1.62,
                        block_interaction_range: 4.5,
                        may_build: true,
                        can_use_game_master_blocks: false,
                        text_filtering: false,
                        prevents_block_drops: false,
                        respawn: None,
                    };
                    drop(world);
                    let _ =
                        mc_bamboo_blocks::destroy_block(&mut level, &mut ticks, &actor, moving_pos);
                    // 玩家挖掘在 `removeBlock` 之后才进 `playerDestroy` -> `dropResources`。
                    // Player mining runs `playerDestroy` -> `dropResources` after `removeBlock`.
                    let mut world = World::new(&mut level, &mut ticks);
                    world.drop_resources(moving_state, moving_pos);
                }
                other => panic!("unknown moving_piston case {other}"),
            }
        }

        let pos_air = level
            .blocks
            .get(&moving_pos)
            .copied()
            .unwrap_or(BlockState::AIR)
            .is_air();
        let base_air = level
            .blocks
            .get(&base_pos)
            .copied()
            .unwrap_or(BlockState::AIR)
            .is_air();
        let primed_tnt_spawned = level
            .entities
            .iter()
            .any(|e| matches!(e.kind, EntityKind::Tnt(_)));
        let xp_total: i32 = level
            .entities
            .iter()
            .filter(|e| !e.removed)
            .filter_map(|e| match &e.kind {
                EntityKind::ExperienceOrb(orb) => Some(orb.value),
                _ => None,
            })
            .sum();

        let expected = MovingPistonDropOutcome {
            pos_air: case.pos_air,
            base_air: case.base_air,
            primed_tnt_spawned: case.primed_tnt_spawned,
            xp_total: case.xp_total,
            items: case.items.clone(),
            level_seed: case.level_seed,
        };
        let ours = MovingPistonDropOutcome {
            pos_air,
            base_air,
            primed_tnt_spawned,
            xp_total,
            items: collect_items(&level),
            level_seed: level.random.source().seed(),
        };
        if ours != expected {
            self.mismatch(format!(
                "{}: official {expected:?}, bamboo {ours:?}",
                case.name
            ));
        }
    }

    /// 同一次爆炸里的牛、画、船、物品：一张表、一遍处理，事件按表里的段顺序发。
    ///
    /// A cow, a painting, a boat and an item in one blast: one list, one pass, with events in
    /// the list's section order.
    pub(super) fn replay_blast_mixed(&mut self, case: &BlastMixedCase) {
        use mc_bamboo_data::{items, registries::entity_type};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        self.steps += 1;
        let first = 1 << 24;
        let creeper = case.name.contains("_creeper_");
        let map = case
            .blocks
            .iter()
            .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
            .collect();
        let mut level = empty_level(map, blaster_player(false, false), true);
        level.players.clear();
        level.rules.mob_griefing = !creeper;
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let (cow, painting, boat, item) = {
            let mut world = World::new(&mut level, &mut ticks);
            // `_sections` 题把牛挪进段 (0, 4, -1)，段顺序排到最后。
            // The `_sections` case moves the cow into section (0, 4, -1), last in section order.
            let cow_at = if case.name.ends_with("_sections") {
                Vec3::new(10.5, 64.0, -1.5)
            } else {
                Vec3::new(4.5, 64.0, 11.0)
            };
            let mut cow = Entity::by_mob_type(MobType::Cow, cow_at);
            cow.with_mob(|_, mob| mob.no_ai = true);
            let cow = world.spawn_entity(cow);
            let painting = world.spawn_entity(Entity::painting(
                BlockPos::new(4, 64, 1),
                Direction::South,
                mc_bamboo_data::painting::DEFAULT_VARIANT,
            ));
            let boat = world.spawn_entity(Entity::boat(
                entity_type::OAK_BOAT,
                Vec3::new(-3.0, 64.0, 3.5),
            ));
            let item = world.spawn_entity(Entity::ground_item_with_delta(
                Vec3::new(12.0, 64.0, 3.5),
                ItemStack::new(items::STONE, 1),
                Vec3::default(),
            ));
            (cow, painting, boat, item)
        };
        level.game_event_listeners.observed = Some(Vec::new());
        {
            let mut world = World::new(&mut level, &mut ticks);
            let center = Vec3::new(4.5, 64.0 + f64::from(0.98_f32) * 0.0625, 3.5);
            let feet = Vec3::new(center.x, 64.0, center.z);
            if creeper {
                let mut source = Entity::by_mob_type(MobType::Creeper, feet);
                source.id = first + 9;
                world.explode_mob_for_oracle(&source.split().public, center, 4.0);
            } else {
                let mut tnt = Entity::primed_tnt(feet, 0.0);
                tnt.id = first + 9;
                world.explode_tnt(center, 4.0, Box::new(tnt.split().public), None);
            }
        }
        let events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, context)| {
                format!(
                    "{}|{}@{},{},{}",
                    event.full_name(),
                    context.source_entity.map_or(-1, |uid| uid - first),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                )
            })
            .collect();
        let get = |uid| level.entities.get(uid);
        let pad = |mut state: Vec<i64>, official: &[i64]| {
            // 离表的实体没有额外字段可读：在「还在」之后按官方长度补 0。
            // A departed entity has no extra fields: pad with zeros after `alive`.
            while state.len() < official.len() {
                state.insert(1, 0);
            }
            state
        };
        let cow_state = pad(
            blast_mixed_state(get(cow).as_ref(), |entity| {
                vec![
                    entity
                        .kind
                        .mob()
                        .map_or(0, |mob| i64::from(mob.health.to_bits())),
                ]
            }),
            &case.cow,
        );
        let painting_state = blast_mixed_state(get(painting).as_ref(), |_| Vec::new());
        let boat_state = pad(
            blast_mixed_state(get(boat).as_ref(), |entity| match &entity.kind {
                EntityKind::Boat(boat) => vec![
                    i64::from(boat.damage.to_bits()),
                    i64::from(boat.hurt_time),
                    i64::from(boat.hurt_dir),
                ],
                _ => Vec::new(),
            }),
            &case.boat,
        );
        let item_state = pad(
            blast_mixed_state(get(item).as_ref(), |entity| {
                vec![entity.ground().map_or(0, |ground| i64::from(ground.health))]
            }),
            &case.item,
        );
        let mut drops: Vec<i32> = level
            .entities
            .iter()
            .filter(|entity| !entity.removed && entity.id != item)
            .filter_map(|entity| entity.ground().map(|ground| ground.stack.item))
            .collect();
        drops.sort_unstable();
        for (field, official, ours) in [
            ("cow", &case.cow, &cow_state),
            ("painting", &case.painting, &painting_state),
            ("boat", &case.boat, &boat_state),
            ("item", &case.item, &item_state),
        ] {
            if official != ours {
                self.mismatch(format!(
                    "{} {field}: official {official:?}, bamboo {ours:?}",
                    case.name
                ));
            }
        }
        if drops != case.drops {
            self.mismatch(format!(
                "{} drops: official {:?}, bamboo {drops:?}",
                case.name, case.drops
            ));
        }
        if events != case.events {
            self.mismatch(format!(
                "{} events: official {:?}, bamboo {events:?}",
                case.name, case.events
            ));
        }
    }

    pub(super) fn replay_blast_spawn_after_break(&mut self, case: &BlastSpawnAfterBreakCase) {
        self.cases += 1;
        self.steps += 1;

        let mut map = HashMap::new();
        for x in -8..=8 {
            for z in -8..=8 {
                map.insert(BlockPos::new(x, 61, z), BlockState(blocks::BEDROCK));
            }
        }
        let chained = case.name == "blast_ore_xp_chained_tnt";
        let heart_pos = BlockPos::new(2, 62, 1);
        if chained {
            map.insert(BlockPos::new(0, 62, 0), BlockState(blocks::TNT));
            map.insert(BlockPos::new(2, 62, 0), BlockState(blocks::DIAMOND_ORE));
            map.insert(
                heart_pos,
                BlockState(blocks::CREAKING_HEART).with(NATURAL, true),
            );
        } else {
            map.insert(BlockPos::new(-1, 62, 0), BlockState(blocks::DIAMOND_ORE));
            map.insert(BlockPos::new(0, 62, 0), BlockState(blocks::REDSTONE_ORE));
            map.insert(BlockPos::new(1, 62, 0), BlockState(blocks::SCULK_CATALYST));
            map.insert(BlockPos::new(-1, 62, 1), BlockState(blocks::SCULK_SENSOR));
            map.insert(BlockPos::new(0, 62, 1), BlockState(blocks::SCULK_SHRIEKER));
            map.insert(BlockPos::new(0, 62, -1), BlockState(blocks::SPAWNER));
        }

        let player = blaster_player(false, false);
        let player_uid = player.uid;
        let mut level = empty_level(map, player, true);
        if chained {
            level
                .block_entities
                .insert(Box::new(CreakingHeartEntity::new(heart_pos)));
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let cx = if chained { -2.5 } else { 0.5 };
        let cy = 62.0 + f64::from(0.98_f32) * 0.0625;
        let cz = if chained { 0.5 } else { -1.5 };
        let center = Vec3::new(cx, cy, cz);
        {
            let mut world = World::new(&mut level, &mut ticks);
            match case.name.as_str() {
                "blast_ore_xp_player_tnt" => {
                    let mut tnt = Entity::primed_tnt(Vec3::new(cx, 62.0, cz), 0.0);
                    tnt.id = (1 << 24) + 60;
                    world.explode_tnt(center, 4.0, Box::new(tnt.split().public), Some(player_uid));
                }
                "blast_ore_xp_no_owner_tnt" => {
                    let mut tnt = Entity::primed_tnt(Vec3::new(cx, 62.0, cz), 0.0);
                    tnt.id = (1 << 24) + 60;
                    world.explode_tnt(center, 4.0, Box::new(tnt.split().public), None);
                }
                "blast_ore_xp_creeper" => {
                    let mut creeper = Entity::by_mob_type(MobType::Creeper, center);
                    creeper.id = (1 << 24) + 60;
                    let pub_creeper = creeper.split().public;
                    world.explode_mob_for_oracle(&pub_creeper, center, 3.0);
                }
                "blast_ore_xp_chained_tnt" => {
                    let mut tnt1 = Entity::primed_tnt(Vec3::new(cx, 62.0, cz), 0.0);
                    tnt1.id = (1 << 24) + 60;
                    world.explode_tnt(center, 4.0, Box::new(tnt1.split().public), Some(player_uid));
                    let chained_tnt = world.entity_ids().into_iter().find_map(|id| {
                        let e = world.entity(id)?;
                        if let EntityKind::Tnt(data) = &e.kind {
                            let pos = e.position;
                            let blast_center = Vec3::new(pos.x, e.y_at(0.0625), pos.z);
                            Some((blast_center, e.clone().split().public, data.owner))
                        } else {
                            None
                        }
                    });
                    if let Some((blast_center, public, owner)) = chained_tnt {
                        world.explode_tnt(blast_center, 4.0, Box::new(public), owner);
                    }
                }
                other => panic!("unknown blast_ore_xp case {other}"),
            }
        }

        let expected = BlastSpawnAfterBreakOutcome {
            xp_values: expand_xp_orbs(&case.xp_orbs),
            level_seed: case.level_seed,
        };
        let ours = BlastSpawnAfterBreakOutcome {
            xp_values: collect_xp_values(&level),
            level_seed: level.random.source().seed(),
        };
        if ours != expected {
            self.mismatch(format!(
                "{}: official {expected:?}, bamboo {ours:?}",
                case.name
            ));
        }
    }
}
