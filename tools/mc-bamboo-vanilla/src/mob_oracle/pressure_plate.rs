//! 实体踩压力板的逐刻对拍：猪站在石质压力板上、物品先后落到测重压力板上、箭插在木质压力板上、
//! 矿车停在木质 / 石质压力板上。每刻先跑到期的方块计划刻，再按生成顺序 tick 实体，逐刻比
//! 压力板的状态、计划刻、脚下那一格的 `getBestNeighborSignal`、实体位置和方块音效。
//!
//! Tick-by-tick comparison of entities on pressure plates: a pig on a stone plate, items falling
//! onto weighted plates, an arrow stuck in a wooden plate and minecarts resting on wooden / stone
//! plates. Each tick runs the due block ticks, then the entities; compares the plate, its
//! scheduled tick, the neighbour signal under it, the entity positions and the block sounds.

use mc_bamboo_blocks::{
    BlockState, BlockTicks, Effect, World,
    entity::{Entity, EntityKind, JavaRandom, minecart::MinecartKind, mob::MobType},
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::sounds;
use mc_bamboo_protocol::item::ItemStack;
use serde::Deserialize;

use super::*;

const PLATE: BlockPos = BlockPos::new(0, 64, 0);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PressurePlateCase {
    name: String,
    first_id: i32,
    start_time: i64,
    blocks: Vec<[i32; 4]>,
    /// `[种类, x, y, z, dx, dy, dz, 生成刻, 拿走刻, 物品]`：种类 0 猪、1 物品、2 箭、3 矿车；
    /// 拿走刻是 -1 时一直留着。
    spawns: Vec<[f64; 10]>,
    frames: Vec<PlateFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct PlateFrame {
    plate: u32,
    scheduled: bool,
    signal: i32,
    /// 每个实体 `[x, y, z, 已拿走]`，坐标是原始位。
    entities: Vec<[i64; 4]>,
    /// `[音效, 音源, x, y, z, 音量, 音高]`，只有 `BLOCKS` 音源。
    sounds: Vec<[i64; 7]>,
}

impl PressurePlateCase {
    fn level(&self) -> MobLevel {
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
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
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

/// 照官方一侧的构造：`snapTo(x, y, z, 0, 0)`、`setDeltaMovement`、`RandomSource.create(11 + i)`。
fn spawn(world: &mut World<'_>, index: usize, spawn: &[f64; 10]) -> i32 {
    let position = Vec3::new(spawn[1], spawn[2], spawn[3]);
    let delta = Vec3::new(spawn[4], spawn[5], spawn[6]);
    let entity = match spawn[0] as i32 {
        0 => {
            let mut pig = Entity::by_mob_type(MobType::Pig, position);
            pig.with_mob(|_, mob| {
                mob.no_ai = true;
                mob.persistence_required = true;
            });
            pig
        }
        1 => {
            let stack = ItemStack::new(spawn[9] as i32, 1);
            Entity::ground_item_with_delta(position, stack, delta)
        }
        2 => Entity::arrow(position),
        _ => Entity::minecart(MinecartKind::Rideable, position),
    };
    let id = world.spawn_entity(entity);
    world.with_entity_mut(id, &mut |entity| {
        entity.random = JavaRandom::new(11 + index as i64);
        entity.position = position;
        entity.old_position = position;
        entity.delta = delta;
        entity.y_rot = 0.0;
        match &mut entity.kind {
            EntityKind::Arrow(arrow) => arrow.pitch = 0.0,
            EntityKind::Item(item) => item.pickup_delay = 40,
            _ => {}
        }
    });
    id
}

pub(super) fn block_sounds(effects: &[Effect]) -> Vec<[i64; 7]> {
    effects
        .iter()
        .filter_map(|effect| match *effect {
            Effect::Sound {
                sound,
                source,
                x,
                y,
                z,
                volume,
                pitch,
                ..
            } if source == sounds::BLOCKS => Some([
                i64::from(sound),
                i64::from(source.id()),
                x.to_bits() as i64,
                y.to_bits() as i64,
                z.to_bits() as i64,
                i64::from(volume.to_bits() as i32),
                i64::from(pitch.to_bits() as i32),
            ]),
            _ => None,
        })
        .collect()
}

impl Report {
    pub(super) fn replay_pressure_plate(&mut self, case: &PressurePlateCase) {
        self.cases += 1;
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(case.start_time);
        let mut ids: Vec<Option<i32>> = vec![None; case.spawns.len()];
        let mut changed = false;
        for (tick, expected) in case.frames.iter().enumerate() {
            let now = case.start_time + tick as i64;
            ticks.set_time(now);
            let mut effects = Vec::new();
            if tick > 0 {
                let outcome = mc_bamboo_blocks::run_due_ticks(&mut level, &mut ticks, now);
                effects.extend(outcome.effects);
            }
            {
                let mut world = World::new(&mut level, &mut ticks);
                for (index, entry) in case.spawns.iter().enumerate() {
                    if entry[7] as usize == tick {
                        ids[index] = Some(spawn(&mut world, index, entry));
                    }
                }
                if tick > 0 {
                    world.tick_entities();
                    for (index, entry) in case.spawns.iter().enumerate() {
                        if entry[8] as i64 == tick as i64
                            && let Some(id) = ids[index]
                        {
                            world.with_entity_mut(id, &mut |entity| entity.discard());
                        }
                    }
                }
                effects.extend(world.drain_effects());
            }
            let world = World::new(&mut level, &mut ticks);
            let plate = world.block_state(PLATE);
            let entities = ids
                .iter()
                .map(|id| {
                    match id
                        .and_then(|id| world.entity(id))
                        .filter(|entity| !entity.removed)
                    {
                        Some(entity) => [
                            entity.position.x.to_bits() as i64,
                            entity.position.y.to_bits() as i64,
                            entity.position.z.to_bits() as i64,
                            0,
                        ],
                        None => [0, 0, 0, 1],
                    }
                })
                .collect();
            let ours = PlateFrame {
                plate: plate.0,
                scheduled: world.has_scheduled_tick(PLATE, plate.block()),
                signal: world.best_neighbor_signal(PLATE.below()),
                entities,
                sounds: block_sounds(&effects),
            };
            changed |= expected.plate != case.frames[0].plate;
            if &ours != expected {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
        // 覆盖检查：官方那一侧压力板输出过的信号正是场景想测的那几档。测重压力板随落下的
        // 物品个数换档（轻质 1 → 3 → 4，重质一直是 1）；石质压力板不认矿车。
        // Coverage: the signals the official plate went through are exactly the ones the
        // scene is for. Weighted plates step with the item count; stone ignores minecarts.
        let mut seen: Vec<i32> = case.frames.iter().map(|frame| frame.signal).collect();
        seen.sort_unstable();
        seen.dedup();
        let wanted: &[i32] = match case.name.as_str() {
            "pressure_plate_items_light" => &[0, 1, 3, 4],
            "pressure_plate_items_heavy" => &[0, 1],
            "pressure_plate_minecart_stone" => &[0],
            _ => &[0, 15],
        };
        let released = case.frames.last().map(|frame| frame.plate) == Some(case.frames[0].plate);
        let ends_released = case.name.contains("items") || released;
        if seen != wanted || !changed && wanted.len() > 1 || !ends_released {
            self.mismatch(format!(
                "{}: the official plate went through signals {seen:?} (released at the end: \
                 {released}), the scene wants {wanted:?}",
                case.name
            ));
        }
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}
