//! 风弹触发方块（`TRIGGER_BLOCK`）的官方对拍。
//!
//! 核对玩家风弹、旋风人风弹（`mob_griefing` 开 / 关）与重锤风爆（`wind_burst`）命中全部
//! 覆写 `onExplosionHit` 的方块类后的方块状态、方块 / 流体计划刻、方块事件、音效、
//! 游戏事件、蜜蜂仇恨与世界随机源种子。
//!
//! Official oracle for wind-charge block triggers (`TRIGGER_BLOCK`): replays player wind
//! charges, breeze wind charges (`mob_griefing` on / off) and mace `wind_burst` against
//! every block class overriding `onExplosionHit`, comparing block states, block and fluid
//! scheduled ticks, block events, sounds, game events, bee anger and the level random seed.

use std::collections::HashMap;

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockState, BlockTicks, Effect, EntityStore, LevelRandom, World,
    behaviour::machines::beehive_entity::BeehiveEntity,
    entity::{Entity, ctx::PlayerView, mob::MobType, wind_charge::WindChargeVariant},
    state::{
        ATTACH_FACE, AttachFace, BELL_ATTACHMENT, BellAttachType, CANDLES, DOUBLE_BLOCK_HALF,
        DoubleBlockHalf, FACING, HORIZONTAL_FACING, LIT, OPEN, POWERED, WATERLOGGED,
    },
};
use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::blocks;
use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WindChargeTriggerCase {
    name: String,
    final_blocks: Vec<[i32; 4]>,
    block_ticks: Vec<[i32; 5]>,
    fluid_ticks: Vec<[i32; 5]>,
    block_events: Vec<[i32; 6]>,
    sounds: Vec<[i64; 7]>,
    game_events: Vec<String>,
    bee_target: i32,
    level_seed: i64,
}

fn wind_watcher() -> PlayerView {
    PlayerView {
        main_arm_right: true,
        fall_flying: false,
        shoulder_left: None,
        shoulder_right: None,
        uuid: Some(((1_u128 << 64) | 2_u128).to_be_bytes()),
        uid: (1 << 24) + 1024,
        yaw: 0.0,
        pitch: 0.0,
        position: Vec3::new(5.5, 62.0, 5.5),
        delta: Vec3::default(),
        width: 0.6,
        height: 1.8,
        eye_height: 1.62,
        health: 20.0,
        look_direction: Vec3::view_vector(0.0, 0.0),
        gaze_disguise: false,
        piglin_safe_armor: false,
        alive: true,
        spectator: false,
        game_mode: 0,
        mining_fatigue: None,
        creative: false,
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

fn sound_source_ordinal(source: mc_bamboo_data::SoundSource) -> i64 {
    i64::from(source.id())
}

fn build_level(
    map: HashMap<BlockPos, BlockState>,
    mob_griefing: bool,
    players: Vec<PlayerView>,
) -> MobLevel {
    let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
    rules.mob_griefing = mob_griefing;
    MobLevel {
        raid: None,
        blocks: map,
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
        entities: EntityStore::with_next_id(1 << 24),
        players,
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

impl Report {
    pub(super) fn replay_wind_charge_trigger(&mut self, case: &WindChargeTriggerCase) {
        self.cases += 1;
        self.steps += 1;

        let mob_griefing = case.name != "wind_charge_trigger_player_doors_and_variants"
            && case.name != "wind_charge_trigger_breeze_griefing_off"
            && case.name != "wind_charge_trigger_wind_burst";
        let is_breeze = case.name.starts_with("wind_charge_trigger_breeze_");
        let is_wind_burst = case.name == "wind_charge_trigger_wind_burst";
        let center = match case.name.as_str() {
            "wind_charge_trigger_player_upper_door_only" => Vec3::new(0.5, 66.8, 0.5),
            "wind_charge_trigger_lever_powers_adjacent" => Vec3::new(0.5, 65.4, 1.5),
            _ => Vec3::new(0.5, 64.5, 0.5),
        };

        let mut map = HashMap::new();
        for x in -5..=5 {
            for z in -5..=5 {
                map.insert(BlockPos::new(x, 61, z), BlockState(blocks::STONE));
            }
        }

        let mut players = Vec::new();
        let mut with_bee = false;
        let mut hive_pos = None;

        match case.name.as_str() {
            "wind_charge_trigger_player_all_blocks" => {
                for x in -2..=2 {
                    for z in -2..=2 {
                        map.insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                    }
                }
                map.insert(BlockPos::new(1, 62, 1), BlockState(blocks::REDSTONE_LAMP));
                map.insert(BlockPos::new(1, 62, -1), BlockState(blocks::REDSTONE_LAMP));
                map.insert(
                    BlockPos::new(1, 64, 0),
                    BlockState(blocks::CANDLE).with(CANDLES, 2).with(LIT, true),
                );
                map.insert(
                    BlockPos::new(-1, 64, 0),
                    BlockState(blocks::RED_CANDLE_CAKE).with(LIT, true),
                );
                map.insert(
                    BlockPos::new(0, 64, 1),
                    BlockState(blocks::CANDLE).with(LIT, false),
                );
                map.insert(
                    BlockPos::new(0, 64, -1),
                    BlockState(blocks::BELL)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(BELL_ATTACHMENT, BellAttachType::Floor),
                );
                map.insert(
                    BlockPos::new(1, 64, 1),
                    BlockState(blocks::OAK_BUTTON)
                        .with(ATTACH_FACE, AttachFace::Floor)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(POWERED, false),
                );
                map.insert(
                    BlockPos::new(-1, 64, 1),
                    BlockState(blocks::STONE_BUTTON)
                        .with(ATTACH_FACE, AttachFace::Floor)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(POWERED, true),
                );
                map.insert(
                    BlockPos::new(1, 64, -1),
                    BlockState(blocks::LEVER)
                        .with(ATTACH_FACE, AttachFace::Floor)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(POWERED, false),
                );
                map.insert(
                    BlockPos::new(-1, 64, -1),
                    BlockState(blocks::OAK_FENCE_GATE)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(OPEN, false)
                        .with(POWERED, false),
                );
                map.insert(
                    BlockPos::new(0, 65, 0),
                    BlockState(blocks::OAK_TRAPDOOR)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(OPEN, false)
                        .with(POWERED, false)
                        .with(WATERLOGGED, true),
                );
            }
            "wind_charge_trigger_player_doors_and_variants" => {
                for x in -2..=2 {
                    for z in -2..=2 {
                        map.insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                    }
                }
                let oak_door = BlockState(blocks::OAK_DOOR)
                    .with(HORIZONTAL_FACING, Direction::North)
                    .with(OPEN, false)
                    .with(POWERED, false);
                map.insert(
                    BlockPos::new(1, 64, 0),
                    oak_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower),
                );
                map.insert(
                    BlockPos::new(1, 65, 0),
                    oak_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
                );

                let copper_door = BlockState(blocks::EXPOSED_COPPER_DOOR)
                    .with(HORIZONTAL_FACING, Direction::North)
                    .with(OPEN, true)
                    .with(POWERED, false);
                map.insert(
                    BlockPos::new(-1, 64, 0),
                    copper_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower),
                );
                map.insert(
                    BlockPos::new(-1, 65, 0),
                    copper_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
                );

                let iron_door = BlockState(blocks::IRON_DOOR)
                    .with(HORIZONTAL_FACING, Direction::North)
                    .with(OPEN, false)
                    .with(POWERED, false);
                map.insert(
                    BlockPos::new(0, 64, 1),
                    iron_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower),
                );
                map.insert(
                    BlockPos::new(0, 65, 1),
                    iron_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
                );

                let powered_door = BlockState(blocks::OAK_DOOR)
                    .with(HORIZONTAL_FACING, Direction::North)
                    .with(OPEN, false)
                    .with(POWERED, true);
                map.insert(
                    BlockPos::new(0, 64, -1),
                    powered_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower),
                );
                map.insert(
                    BlockPos::new(0, 65, -1),
                    powered_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
                );

                map.insert(
                    BlockPos::new(1, 64, 1),
                    BlockState(blocks::COPPER_TRAPDOOR)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(OPEN, true)
                        .with(POWERED, false),
                );
                map.insert(
                    BlockPos::new(-1, 64, 1),
                    BlockState(blocks::IRON_TRAPDOOR)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(OPEN, false)
                        .with(POWERED, false),
                );
                map.insert(
                    BlockPos::new(1, 64, -1),
                    BlockState(blocks::OAK_TRAPDOOR)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(OPEN, false)
                        .with(POWERED, true),
                );
                map.insert(
                    BlockPos::new(-1, 64, -1),
                    BlockState(blocks::OAK_FENCE_GATE)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(OPEN, true)
                        .with(POWERED, false),
                );
                map.insert(
                    BlockPos::new(0, 63, 0),
                    BlockState(blocks::OAK_FENCE_GATE)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(OPEN, false)
                        .with(POWERED, true),
                );
                map.insert(
                    BlockPos::new(0, 65, 0),
                    BlockState(blocks::LEVER)
                        .with(ATTACH_FACE, AttachFace::Ceiling)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(POWERED, true),
                );
            }
            "wind_charge_trigger_player_upper_door_only" => {
                map.insert(BlockPos::new(1, 63, 0), BlockState(blocks::STONE));
                let oak_door = BlockState(blocks::OAK_DOOR)
                    .with(HORIZONTAL_FACING, Direction::North)
                    .with(OPEN, false)
                    .with(POWERED, false);
                map.insert(
                    BlockPos::new(1, 64, 0),
                    oak_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower),
                );
                map.insert(
                    BlockPos::new(1, 65, 0),
                    oak_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
                );
            }
            "wind_charge_trigger_breeze_griefing_on"
            | "wind_charge_trigger_breeze_griefing_off"
            | "wind_charge_trigger_wind_burst" => {
                for x in -3..=3 {
                    for z in -3..=3 {
                        map.insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                    }
                }
                map.insert(
                    BlockPos::new(2, 64, 0),
                    BlockState(blocks::CANDLE).with(LIT, true),
                );
                map.insert(
                    BlockPos::new(-2, 64, 0),
                    BlockState(blocks::CANDLE_CAKE).with(LIT, true),
                );
                map.insert(
                    BlockPos::new(0, 64, -2),
                    BlockState(blocks::BELL)
                        .with(HORIZONTAL_FACING, Direction::East)
                        .with(BELL_ATTACHMENT, BellAttachType::Floor),
                );
                map.insert(
                    BlockPos::new(0, 64, 2),
                    BlockState(blocks::STONE_BUTTON)
                        .with(ATTACH_FACE, AttachFace::Floor)
                        .with(HORIZONTAL_FACING, Direction::North),
                );
                let oak_door =
                    BlockState(blocks::OAK_DOOR).with(HORIZONTAL_FACING, Direction::South);
                map.insert(
                    BlockPos::new(2, 64, 2),
                    oak_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower),
                );
                map.insert(
                    BlockPos::new(2, 65, 2),
                    oak_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
                );
                map.insert(
                    BlockPos::new(-2, 64, 2),
                    BlockState(blocks::COPPER_TRAPDOOR)
                        .with(HORIZONTAL_FACING, Direction::North)
                        .with(WATERLOGGED, true),
                );
                map.insert(
                    BlockPos::new(-2, 64, -2),
                    BlockState(blocks::OAK_FENCE_GATE).with(HORIZONTAL_FACING, Direction::West),
                );
                map.insert(
                    BlockPos::new(2, 64, -2),
                    BlockState(blocks::LEVER)
                        .with(ATTACH_FACE, AttachFace::Floor)
                        .with(HORIZONTAL_FACING, Direction::North),
                );
                if is_breeze {
                    let pos = BlockPos::new(0, 64, 0);
                    map.insert(
                        pos,
                        BlockState(blocks::BEE_NEST).with(FACING, Direction::South),
                    );
                    hive_pos = Some(pos);
                    players.push(wind_watcher());
                    with_bee = true;
                }
            }
            "wind_charge_trigger_lever_powers_adjacent" => {
                map.insert(BlockPos::new(0, 63, 1), BlockState(blocks::STONE));
                map.insert(
                    BlockPos::new(0, 64, 1),
                    BlockState(blocks::LEVER)
                        .with(ATTACH_FACE, AttachFace::Floor)
                        .with(HORIZONTAL_FACING, Direction::North),
                );
                map.insert(
                    BlockPos::new(0, 62, 1),
                    BlockState(blocks::OAK_TRAPDOOR).with(HORIZONTAL_FACING, Direction::North),
                );
                map.insert(
                    BlockPos::new(0, 63, 2),
                    BlockState(blocks::OAK_FENCE_GATE).with(HORIZONTAL_FACING, Direction::North),
                );
                let oak_door =
                    BlockState(blocks::OAK_DOOR).with(HORIZONTAL_FACING, Direction::North);
                map.insert(
                    BlockPos::new(1, 62, 1),
                    oak_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower),
                );
                map.insert(
                    BlockPos::new(1, 63, 1),
                    oak_door.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
                );
            }
            other => panic!("unknown wind charge trigger case: {other}"),
        }

        let mut level = build_level(map, mob_griefing, players);
        level.game_event_listeners.observed = Some(Vec::new());
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        if let Some(pos) = hive_pos {
            level
                .block_entities
                .insert(Box::new(BeehiveEntity::new(pos)));
        }
        let bee_id = if with_bee {
            let mut bee = Entity::by_mob_type(MobType::Bee, Vec3::new(4.5, 63.0, 4.5));
            bee.id = (1 << 24) + 10;
            bee.with_mob(|_, mob| {
                mob.no_ai = true;
            });
            assert!(level.entities.admit_row(bee.split()));
            let _ = level.entities.take_spawn_snapshots();
            Some((1 << 24) + 10)
        } else {
            None
        };

        let effects = {
            let mut world = World::new(&mut level, &mut ticks);
            if is_wind_burst {
                world.explode_wind_burst(center, 3.5, 1.2);
            } else {
                let variant = if is_breeze {
                    WindChargeVariant::Breeze
                } else {
                    WindChargeVariant::Player
                };
                let can_trigger = match variant {
                    WindChargeVariant::Player => true,
                    WindChargeVariant::Breeze => world.block_game_rules().mob_griefing,
                };
                world.explode_wind_charge(
                    center,
                    variant.radius(),
                    variant.knockback(),
                    (1 << 24) + 60,
                    variant.entity_type(),
                    can_trigger,
                    variant.style(),
                    true,
                );
            }
            world.into_effects()
        };

        let mut final_blocks = Vec::new();
        for x in -5..=5 {
            for y in 61..=68 {
                for z in -5..=5 {
                    let state = level
                        .blocks
                        .get(&BlockPos::new(x, y, z))
                        .copied()
                        .unwrap_or(BlockState::AIR);
                    if !state.is_air() {
                        final_blocks.push([x, y, z, state.0 as i32]);
                    }
                }
            }
        }
        if final_blocks != case.final_blocks {
            self.mismatch(format!(
                "{} finalBlocks: official {:?}, bamboo {final_blocks:?}",
                case.name, case.final_blocks
            ));
        }

        let mut block_ticks: Vec<[i32; 5]> = ticks
            .pending()
            .map(|tick| {
                [
                    tick.pos.x,
                    tick.pos.y,
                    tick.pos.z,
                    tick.block as i32,
                    tick.trigger_tick as i32,
                ]
            })
            .collect();
        block_ticks.sort();
        if block_ticks != case.block_ticks {
            self.mismatch(format!(
                "{} blockTicks: official {:?}, bamboo {block_ticks:?}",
                case.name, case.block_ticks
            ));
        }

        let mut fluid_ticks: Vec<[i32; 5]> = ticks
            .pending_fluids()
            .map(|tick| {
                [
                    tick.pos.x,
                    tick.pos.y,
                    tick.pos.z,
                    tick.fluid,
                    tick.trigger_tick as i32,
                ]
            })
            .collect();
        fluid_ticks.sort();
        if fluid_ticks != case.fluid_ticks {
            self.mismatch(format!(
                "{} fluidTicks: official {:?}, bamboo {fluid_ticks:?}",
                case.name, case.fluid_ticks
            ));
        }

        let mut block_events = Vec::new();
        while let Some(ev) = level.block_events.pop() {
            block_events.push([
                ev.pos.x,
                ev.pos.y,
                ev.pos.z,
                ev.block as i32,
                ev.param_a,
                ev.param_b,
            ]);
        }
        if block_events != case.block_events {
            self.mismatch(format!(
                "{} blockEvents: official {:?}, bamboo {block_events:?}",
                case.name, case.block_events
            ));
        }

        let sounds: Vec<[i64; 7]> = effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Sound {
                    sound,
                    source,
                    x,
                    y,
                    z,
                    volume,
                    pitch,
                    ..
                } => Some([
                    i64::from(*sound),
                    sound_source_ordinal(*source),
                    x.to_bits() as i64,
                    y.to_bits() as i64,
                    z.to_bits() as i64,
                    i64::from(volume.to_bits() as i32),
                    i64::from(pitch.to_bits() as i32),
                ]),
                _ => None,
            })
            .collect();
        if sounds != case.sounds {
            self.mismatch(format!(
                "{} sounds: official {:?}, bamboo {sounds:?}",
                case.name, case.sounds
            ));
        }

        let game_events: Vec<String> = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|(event, at, ctx)| {
                let has_source = i32::from(ctx.source_entity.is_some());
                let state_id = ctx.affected_state.map_or(-1, |s| s.0 as i32);
                format!(
                    "{}|{has_source}|{state_id}@{},{},{}",
                    event.full_name(),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                )
            })
            .collect();
        if game_events != case.game_events {
            self.mismatch(format!(
                "{} gameEvents: official {:?}, bamboo {game_events:?}",
                case.name, case.game_events
            ));
        }

        let bee_target = bee_id
            .and_then(|id| level.entities.get(id))
            .and_then(|e| e.kind.mob().and_then(|m| m.target))
            .map(|uid| uid - ((1 << 24) + 1024))
            .unwrap_or(-1);
        if bee_target != case.bee_target {
            self.mismatch(format!(
                "{} beeTarget: official {}, bamboo {bee_target}",
                case.name, case.bee_target
            ));
        }

        let level_seed = level.random.source().seed();
        if level_seed != case.level_seed {
            self.mismatch(format!(
                "{} levelSeed: official {}, bamboo {level_seed}",
                case.name, case.level_seed
            ));
        }
    }
}
