//! 村庄刷怪器场景：平地、一名玩家、固定种子、真 POI（有人住的床、钟），逐刻跑官方
//! `CatSpawner` / `VillageSiege` 和 Bamboo 的
//! [`village_spawners`](mc_bamboo_blocks::entity::mob::village_spawners)，比较每次刷出来的
//! 猫和僵尸、世界随机源和刷怪器的最终状态。
//!
//! Village spawner scenes: flat ground, one player, a fixed seed and real POI (occupied
//! beds, bells). Run vanilla `CatSpawner` / `VillageSiege` and Bamboo's
//! [`village_spawners`](mc_bamboo_blocks::entity::mob::village_spawners) tick by tick and
//! compare every spawned cat and zombie, the level random and the spawners' final state.

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockState, BlockTicks, LevelRandom, World,
    entity::{
        Entities, Entity,
        mob::village_spawners::{CatSpawner, SiegePlayer, SiegeState, VillageSiege},
    },
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::blocks;
use mc_bamboo_protocol::packet::play::EquipmentSlot;
use serde::Deserialize;

use super::{MobLevel, Report, ZombieFacts};

/// Java 一侧发送的场景。`steps` 只含真的刷出东西的刻。
///
/// The scene sent by the Java side. `steps` holds only ticks that spawned something.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Case {
    name: String,
    siege: bool,
    seed: i64,
    ticks: i32,
    clock_start: i64,
    bright: bool,
    /// 床和钟：x、y、z、状态 ID。
    ///
    /// Beds and bells: x, y, z, state id.
    poi_blocks: Vec<[i32; 4]>,
    /// 占了票（有人住）的床头。
    ///
    /// Bed heads with a taken ticket (occupied).
    taken: Vec<[i32; 3]>,
    end_world_seed: i64,
    end_cat_tick: i32,
    end_siege: String,
    steps: Vec<Step>,
}

impl Case {
    pub(super) fn name(&self) -> &str {
        &self.name
    }
}

#[derive(Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Step {
    tick: i64,
    world_seed: i64,
    /// 每只：类型、x*2、y、z*2、朝向位、幼年、左撇子、不会消失、主手、头盔。
    ///
    /// Each: type, x*2, y, z*2, yaw bits, baby, left-handed, persistent, main hand, helmet.
    spawned: Vec<[i32; 10]>,
    /// 猫的 `花色|叫声`，别的生物是 `-`。
    ///
    /// A cat's `variant|sound variant`, `-` for other mobs.
    variants: Vec<String>,
}

impl Report {
    pub(super) fn replay_village_spawner(&mut self, case: &Case) {
        self.cases += 1;
        let break_test = self.break_test.as_deref();
        let mut level = fixture(case);
        if case.name.starts_with("cat_spawner_hut") && break_test != Some("cat_hut") {
            level.facts.cat_hut_left = Some(if case.name.ends_with("_outside") {
                20
            } else {
                19
            });
            level.facts.cat_hut_origin = case.name.ends_with("_origin");
        }
        let mut ticks = BlockTicks::new();
        let feet = Vec3::new(0.5, -62.0, 0.5);
        let players = [SiegePlayer {
            position: feet,
            spectator: false,
        }];
        // 改坏确认 `cat_spawner_timer`：刷猫倒数从 2 开始，每次尝试都晚一刻。
        // Break check `cat_spawner_timer`: the countdown starts at 2, one tick late.
        let mut cats = CatSpawner {
            next_tick: if break_test == Some("cat_spawner_timer") {
                2
            } else {
                0
            },
        };
        let mut siege = VillageSiege::default();
        // 改坏确认 `village_siege_clock`：时钟早一刻，掷骰和刷僵尸都提前。
        // Break check `village_siege_clock`: the clock runs one tick early.
        let clock_shift = i64::from(break_test == Some("village_siege_clock"));
        let mut ours = Vec::new();
        for tick in 0..case.ticks {
            ticks.set_time(i64::from(tick));
            level.facts.clock = case.clock_start + i64::from(tick) + clock_shift;
            let present = level.entities.len();
            let seed = {
                let mut world = World::new(&mut level, &mut ticks);
                if case.siege {
                    siege.tick(&mut world, &players, true);
                } else {
                    cats.tick(&mut world, &[feet]);
                }
                world.random().seed()
            };
            let fresh: Vec<Entity> = level.entities.iter().skip(present).collect();
            if !fresh.is_empty() {
                ours.push(Step {
                    tick: i64::from(tick),
                    world_seed: seed,
                    spawned: fresh.iter().map(row).collect(),
                    variants: fresh.iter().map(variants).collect(),
                });
            }
        }
        self.steps += usize::try_from(case.ticks).unwrap_or(0);
        let end_seed = level.random.source().seed();
        let end_siege = format!(
            "{}:{}:{}:{}",
            siege.has_setup_siege,
            match siege.state {
                SiegeState::Done => "SIEGE_DONE",
                SiegeState::Tonight => "SIEGE_TONIGHT",
            },
            siege.zombies_to_spawn,
            siege.next_spawn_time
        );
        if end_seed != case.end_world_seed
            || cats.next_tick != case.end_cat_tick
            || end_siege != case.end_siege
        {
            self.mismatch(format!(
                "{}: official ends at seed {} cat timer {} siege {}, Bamboo at seed {} cat timer {} siege {}",
                case.name,
                case.end_world_seed,
                case.end_cat_tick,
                case.end_siege,
                end_seed,
                cats.next_tick,
                end_siege
            ));
        }
        for (index, (official, bamboo)) in case.steps.iter().zip(&ours).enumerate() {
            if official != bamboo {
                self.mismatch(format!(
                    "{} spawn {index}: official {official:?}, Bamboo {bamboo:?}",
                    case.name
                ));
            }
        }
        if case.steps.len() != ours.len() {
            self.mismatch(format!(
                "{}: official spawned on {} ticks, Bamboo on {}",
                case.name,
                case.steps.len(),
                ours.len()
            ));
        }
        println!(
            "{}: {} ticks, {} spawns",
            case.name,
            case.ticks,
            ours.iter().map(|step| step.spawned.len()).sum::<usize>()
        );
    }
}

/// 一只刷出来的生物的比较行。
///
/// The comparison row of one spawned mob.
fn row(entity: &Entity) -> [i32; 10] {
    let mob = entity.kind.mob().expect("village spawners spawn mobs");
    [
        mob.mob_type.entity_type(),
        (entity.position.x * 2.0) as i32,
        entity.position.y as i32,
        (entity.position.z * 2.0) as i32,
        entity.y_rot.to_bits() as i32,
        i32::from(mob.is_baby()),
        i32::from(mob.left_handed),
        i32::from(mob.persistence_required),
        mob.equipment.get(EquipmentSlot::MainHand).item,
        mob.equipment.get(EquipmentSlot::Head).item,
    ]
}

fn variants(entity: &Entity) -> String {
    match entity.kind.mob() {
        Some(mob) if mob.mob_type == mc_bamboo_blocks::entity::mob::MobType::Cat => {
            format!(
                "{}|{}",
                mob.cat.variant_name(),
                mob.cat.sound_variant_name()
            )
        }
        _ => "-".to_owned(),
    }
}

/// 和 Java 夹具相同的平地、床和钟、玩家和随机源。
///
/// The same flat ground, beds and bells, player and random source as the Java fixture.
fn fixture(case: &Case) -> MobLevel {
    let mut cells = std::collections::HashMap::new();
    for x in -80..80 {
        for z in -80..80 {
            cells.insert(BlockPos::new(x, -63, z), BlockState(blocks::GRASS_BLOCK));
        }
    }
    for &[x, y, z, state] in &case.poi_blocks {
        cells.insert(BlockPos::new(x, y, z), BlockState(state as u32));
    }
    let mut level = MobLevel {
        raid: None,
        blocks: cells,
        random: LevelRandom::new(case.seed),
        loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
        looting: Vec::new(),
        rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
        facts: ZombieFacts {
            difficulty: 2,
            sky_darken: if case.bright { 0 } else { 11 },
            bright_outside: case.bright,
            clock: case.clock_start,
            sea_level: -63,
            ..ZombieFacts::default()
        },
        natural_spawn: None,
        biome: None,
        redstone: Default::default(),
        block_entities: BlockEntities::default(),
        block_events: BlockEvents::default(),
        game_event_listeners: Default::default(),
        warden_warnings: Default::default(),
        darkness_ticks: 0,
        poi: mc_bamboo_world::poi::PoiStore::new(),
        entities: Entities::with_next_id(2),
        players: vec![super::bat::player_view(1, [0.5, -62.0, 0.5])],
        game: None,
        inhabited: Default::default(),
        mob_teams: Default::default(),
        ignore_bed_monsters: false,
        short_hunger: false,
        wrong_was_hurt: false,
        containers: Default::default(),
        container_open_counts: Default::default(),
        explosion_break: 0,
        shoulder: Default::default(),
    };
    level.register_poi_from_blocks();
    for &[x, y, z] in &case.taken {
        mc_bamboo_blocks::Level::poi_take(&mut level, BlockPos::new(x, y, z), u32::MAX);
    }
    level
}
