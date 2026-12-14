//! 催发体经验消耗、羊毛遮挡边界与幽匿感测体 `stepOn` 对拍。
//!
//! Oracle replays for sculk catalyst experience consumption, wool occlusion scope,
//! and `SculkSensorBlock.stepOn`.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CatalystMobXpCase {
    name: String,
    bloom: bool,
    far_bloom: bool,
    bloom_sounds: usize,
    cursors: Vec<[i32; 4]>,
    far_cursors: Vec<[i32; 4]>,
    xp_orbs: usize,
    xp_total: i32,
    xp_consumed: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WoolOcclusionCase {
    name: String,
    reacted: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SculkSensorStepOnCase {
    name: String,
    frames: Vec<[i32; 3]>,
}

/// `SculkShriekerBlock.stepOn` 的一题：每刻 `[尖叫中, 方块实体警告等级, 追踪器警告等级, 冷却,
/// 距上次警告的刻数, 黑暗]`，和每刻的世界事件、游戏事件源。
///
/// One `SculkShriekerBlock.stepOn` scene: per tick `[shrieking, block entity warning level,
/// tracker warning level, cooldown, ticks since the last warning, darkness]`, plus each tick's
/// level events and game event sources.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SculkShriekerStepOnCase {
    name: String,
    frames: Vec<[i32; 6]>,
    events: Vec<String>,
}

fn empty_mob_level() -> MobLevel {
    MobLevel {
        raid: None,
        blocks: Default::default(),
        random: LevelRandom::new(1),
        loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
        looting: Vec::new(),
        rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
        facts: ZombieFacts {
            difficulty: 2,
            clock: 1000,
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
        containers: Default::default(),
        container_open_counts: Default::default(),
        explosion_break: 0,
        shoulder: Default::default(),
        poi: mc_bamboo_world::poi::PoiStore::new(),
        entities: Entities::with_next_id(1),
        players: Vec::new(),
        game: None,
        inhabited: Default::default(),
        mob_teams: Default::default(),
        ignore_bed_monsters: false,
        short_hunger: false,
        wrong_was_hurt: false,
    }
}

impl Report {
    /// 催发体旁击杀活体生物：核对不两头给经验、动物/幼年经验、双催发体只吃一次、羊毛不挡催发体。
    ///
    /// Kill a living mob near sculk catalyst(s): verify no double XP, animal/baby reward,
    /// single consumption across two catalysts, and wool not occluding catalyst listeners.
    pub(super) fn replay_catalyst_mob_xp(&mut self, case: &CatalystMobXpCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let sample = mc_bamboo_game::boat_facts::replay_catalyst_mob_xp(name);
        if sample.bloom != case.bloom {
            self.mismatch(format!(
                "{name} bloom: official {}, bamboo {}",
                case.bloom, sample.bloom
            ));
        }
        self.steps += 1;
        if sample.far_bloom != case.far_bloom {
            self.mismatch(format!(
                "{name} farBloom: official {}, bamboo {}",
                case.far_bloom, sample.far_bloom
            ));
        }
        self.steps += 1;
        if sample.bloom_sounds != case.bloom_sounds {
            self.mismatch(format!(
                "{name} bloomSounds: official {}, bamboo {}",
                case.bloom_sounds, sample.bloom_sounds
            ));
        }
        self.steps += 1;
        if sample.cursors != case.cursors {
            self.mismatch(format!(
                "{name} cursors: official {:?}, bamboo {:?}",
                case.cursors, sample.cursors
            ));
        }
        self.steps += 1;
        if sample.far_cursors != case.far_cursors {
            self.mismatch(format!(
                "{name} farCursors: official {:?}, bamboo {:?}",
                case.far_cursors, sample.far_cursors
            ));
        }
        self.steps += 1;
        if sample.xp_orbs != case.xp_orbs || sample.xp_total != case.xp_total {
            self.mismatch(format!(
                "{name} xp: official {} orbs ({} xp), bamboo {} orbs ({} xp)",
                case.xp_orbs, case.xp_total, sample.xp_orbs, sample.xp_total
            ));
        }
        self.steps += 1;
        if sample.xp_consumed != case.xp_consumed {
            self.mismatch(format!(
                "{name} xpConsumed: official {}, bamboo {}",
                case.xp_consumed, sample.xp_consumed
            ));
        }
        self.steps += 1;
        println!(
            "{name}: bloom={} far_bloom={} cursors={:?} xp_orbs={} xp_total={} consumed={}",
            sample.bloom,
            sample.far_bloom,
            sample.cursors,
            sample.xp_orbs,
            sample.xp_total,
            sample.xp_consumed
        );
    }

    /// 羊毛遮挡边界：羊毛阻挡感测体和悦灵音符盒振动，但不阻挡悦灵的唱片机监听者。
    ///
    /// Wool occlusion scope: wool blocks sculk sensor and allay note-block vibrations,
    /// but does not block `Allay.JukeboxListener`.
    pub(super) fn replay_wool_occlusion(&mut self, case: &WoolOcclusionCase) {
        use mc_bamboo_blocks::{
            BlockState, BlockTicks, World,
            behaviour::misc::sculk_entity,
            entity::{
                Entity, JavaRandom,
                mob::{MobType, brain::memory::MemoryType},
            },
            game_event::{GameEvent, dispatch::EventContext},
            state::{SCULK_SENSOR_PHASE, SculkSensorPhase},
        };
        use mc_bamboo_core::{BlockPos, Vec3};
        use mc_bamboo_data::blocks;

        self.cases += 1;
        let name = case.name.as_str();
        let mut level = empty_mob_level();
        for x in -2..=8 {
            for z in -4..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        for y in 62..=68 {
            for z in -3..=3 {
                level
                    .blocks
                    .insert(BlockPos::new(3, y, z), BlockState(blocks::WHITE_WOOL));
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let reacted = if name == "wool_occlusion_sculk_sensor" {
            let sensor_pos = BlockPos::new(5, 64, 0);
            level
                .blocks
                .insert(sensor_pos, BlockState(blocks::SCULK_SENSOR).default_state());
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block_entity(sculk_entity::create_block_entity(sensor_pos, false));
                world.game_event(
                    GameEvent::Step,
                    Vec3::new(1.5, 64.5, 0.5),
                    EventContext::default(),
                );
            }
            for step in 1..=10_i64 {
                ticks.set_time(1000 + step);
                let _ = mc_bamboo_blocks::run_due_ticks(&mut level, &mut ticks, 1000 + step);
                let _ = mc_bamboo_blocks::run_block_entity_tick(&mut level, &mut ticks);
            }
            level
                .blocks
                .get(&sensor_pos)
                .copied()
                .unwrap_or(BlockState::AIR)
                .get(SCULK_SENSOR_PHASE)
                == SculkSensorPhase::Active
        } else {
            let source_pos = BlockPos::new(5, 64, 0);
            if name == "wool_occlusion_allay_jukebox" {
                level.blocks.insert(source_pos, BlockState(blocks::JUKEBOX));
            } else {
                level
                    .blocks
                    .insert(source_pos, BlockState(blocks::NOTE_BLOCK));
            }
            let allay_uid = {
                let mut world = World::new(&mut level, &mut ticks);
                let mut allay = Entity::by_mob_type(MobType::Allay, Vec3::new(1.5, 64.5, 0.5));
                allay.random = JavaRandom::new(7);
                world.spawn_entity(allay)
            };
            let at = Vec3::new(5.5, 64.5, 0.5);
            if name == "wool_occlusion_allay_jukebox" {
                {
                    let mut world = World::new(&mut level, &mut ticks);
                    world.game_event(GameEvent::JukeboxPlay, at, EventContext::default());
                }
                level
                    .entities
                    .get(allay_uid)
                    .is_some_and(|e| e.kind.mob().is_some_and(|mob| mob.allay.dancing))
            } else {
                {
                    let mut world = World::new(&mut level, &mut ticks);
                    world.game_event(GameEvent::NoteBlockPlay, at, EventContext::default());
                }
                for step in 1..=10_i64 {
                    ticks.set_time(1000 + step);
                    let mut world = World::new(&mut level, &mut ticks);
                    world.tick_entities();
                }
                level.entities.get(allay_uid).is_some_and(|e| {
                    e.kind.mob().is_some_and(|mob| {
                        mob.brain
                            .as_ref()
                            .and_then(|b| b.memories.global_pos(MemoryType::LikedNoteblockPosition))
                            .is_some()
                    })
                })
            }
        };

        if reacted != case.reacted {
            self.mismatch(format!(
                "{name} reacted: official {}, bamboo {}",
                case.reacted, reacted
            ));
        }
        self.steps += 1;
        println!("{name}: reacted={reacted}");
    }

    /// `SculkSensorBlock.stepOn` 对拍：牛、监守者、潜行玩家、校频背面阻挡/放行、掉落物。
    ///
    /// Replay `SculkSensorBlock.stepOn` for a cow, warden, sneaking player, calibrated
    /// sensor with blocking/matching back signal, and ground item.
    pub(super) fn replay_sculk_sensor_step_on(&mut self, case: &SculkSensorStepOnCase) {
        use mc_bamboo_blocks::{
            BlockState, BlockTicks, World,
            behaviour::misc::sculk_entity::{self, SculkSensorEntity},
            entity::{Entity, EntityKind, GroundItem, JavaRandom, mob::MobType},
            state::{
                HORIZONTAL_FACING, NORTH_REDSTONE, POWER, RedstoneSide, SCULK_SENSOR_PHASE,
                SOUTH_REDSTONE, SculkSensorPhase,
            },
        };
        use mc_bamboo_core::{BlockPos, Direction, Vec3};
        use mc_bamboo_data::{blocks, items};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let frames = if name == "sculk_sensor_step_on_sneaking_player" {
            mc_bamboo_game::boat_facts::replay_sculk_sensor_step_on_player()
        } else {
            let calibrated = name.contains("_calibrated_");
            let sensor_pos = BlockPos::new(4, 64, 4);
            let mut level = empty_mob_level();
            for x in 0..=10 {
                for z in 0..=10 {
                    level
                        .blocks
                        .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                }
            }
            let sensor_state = if calibrated {
                BlockState(blocks::CALIBRATED_SCULK_SENSOR)
                    .default_state()
                    .with(HORIZONTAL_FACING, Direction::North)
            } else {
                BlockState(blocks::SCULK_SENSOR).default_state()
            };
            level.blocks.insert(sensor_pos, sensor_state);
            if calibrated {
                let back_power = if name.ends_with("_allowed") { 1 } else { 2 };
                level.blocks.insert(
                    BlockPos::new(4, 64, 5),
                    BlockState(blocks::REDSTONE_WIRE)
                        .default_state()
                        .with(POWER, back_power)
                        .with(NORTH_REDSTONE, RedstoneSide::Side)
                        .with(SOUTH_REDSTONE, RedstoneSide::Side),
                );
            }
            let mut ticks = BlockTicks::default();
            ticks.set_time(1000);
            {
                let mut world = World::new(&mut level, &mut ticks);
                world.set_block_entity(sculk_entity::create_block_entity(sensor_pos, calibrated));
                let mut entity = if name == "sculk_sensor_step_on_warden" {
                    let mut e = Entity::by_mob_type(MobType::Warden, Vec3::new(4.5, 64.5, 4.5));
                    e.with_mob(|_, mob| mob.no_ai = true);
                    e.random = JavaRandom::new(9);
                    e
                } else if name == "sculk_sensor_step_on_item" {
                    Entity::new(
                        EntityKind::Item(GroundItem::new(ItemStack::new(items::STICK, 1), false)),
                        Vec3::new(4.5, 64.5, 4.5),
                    )
                } else {
                    let mut e = Entity::by_mob_type(MobType::Cow, Vec3::new(4.5, 64.5, 4.5));
                    e.with_mob(|_, mob| mob.no_ai = true);
                    e.random = JavaRandom::new(9);
                    e
                };
                entity.on_ground = true;
                world.spawn_entity(entity);
            }

            let mut out = Vec::with_capacity(5);
            for step in 1..=5_i64 {
                let now = 1000 + step;
                ticks.set_time(now);
                {
                    let mut world = World::new(&mut level, &mut ticks);
                    world.tick_entities();
                }
                let _ = mc_bamboo_blocks::run_due_ticks(&mut level, &mut ticks, now);
                let _ = mc_bamboo_blocks::run_block_entity_tick(&mut level, &mut ticks);
                let world = World::new(&mut level, &mut ticks);
                let st = world.block_state(sensor_pos);
                let phase = match st.get(SCULK_SENSOR_PHASE) {
                    SculkSensorPhase::Inactive => 0,
                    SculkSensorPhase::Active => 1,
                    SculkSensorPhase::Cooldown => 2,
                };
                let power = st.get(POWER);
                let freq = world
                    .block_entity::<SculkSensorEntity>(sensor_pos)
                    .map(|be| be.last_frequency())
                    .unwrap_or(0);
                out.push([phase, power, freq]);
            }
            out
        };

        if frames != case.frames {
            self.mismatch(format!(
                "{name} frames: official {:?}, bamboo {:?}",
                case.frames, frames
            ));
        }
        self.steps += 1;
        println!("{name}: frames={frames:?}");
    }

    /// `SculkShriekerBlock.stepOn` 对拍：玩家站在尖啸体上逐刻比尖叫、警告、冷却和黑暗，
    /// 再比世界事件和游戏事件源。
    ///
    /// Replay `SculkShriekerBlock.stepOn`: a player standing on a shrieker, compared tick by
    /// tick on shrieking, warnings, cooldown and darkness, then on level events and game event
    /// sources.
    pub(super) fn replay_sculk_shrieker_step_on(&mut self, case: &SculkShriekerStepOnCase) {
        self.cases += 1;
        let name = case.name.as_str();
        let sample = mc_bamboo_game::boat_facts::replay_sculk_shrieker_step_on(
            name,
            case.frames.len() as i32,
        );
        if let Some(tick) = (0..case.frames.len().max(sample.frames.len()))
            .find(|&i| case.frames.get(i) != sample.frames.get(i))
        {
            self.mismatch(format!(
                "{name} tick {}: official {:?}, bamboo {:?}",
                tick + 1,
                case.frames.get(tick),
                sample.frames.get(tick)
            ));
        }
        if sample.events != case.events {
            self.mismatch(format!(
                "{name} events: official {:?}, bamboo {:?}",
                case.events, sample.events
            ));
        }
        self.steps += case.frames.len();
        println!(
            "{name}: {} ticks, events={:?}",
            sample.frames.len(),
            sample.events
        );
    }
}
