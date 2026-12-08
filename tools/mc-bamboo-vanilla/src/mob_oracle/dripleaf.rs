//! 实体站在大型垂滴叶上的逐刻对拍：猪（无 AI）站上去、物品落上去、叶子旁边有红石块、盔甲架从
//! 半空落下、盔甲架往上蹦一点。每刻先跑到期的方块计划刻，再按生成顺序 tick 实体，逐刻比叶子的状态、
//! 计划刻、实体位置和着地、方块音效、游戏事件（带来源）和世界随机源。
//!
//! Tick-by-tick comparison of entities on a big dripleaf: a pig without AI standing on it, an
//! item falling onto it, a leaf next to a redstone block, an armor stand dropping from above and
//! one hopping off it. Each tick runs the due block ticks, then the entities; compares the leaf,
//! its scheduled tick, the entity positions and ground flags, the block sounds, the game events
//! with their sources and the level random.

use mc_bamboo_blocks::{
    BlockState, BlockTicks, World,
    entity::{Entity, EntityKind, JavaRandom, mob::MobType},
    state::{TILT, Tilt},
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_protocol::item::ItemStack;
use serde::Deserialize;

use super::*;

const LEAF: BlockPos = BlockPos::new(0, 64, 0);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DripleafCase {
    name: String,
    first_id: i32,
    start_time: i64,
    blocks: Vec<[i32; 4]>,
    /// `[种类, x, y, z, dx, dy, dz, 生成刻, 拿走刻, 物品]`：种类 0 猪、1 物品、2 盔甲架。
    ///
    /// `[kind, x, y, z, dx, dy, dz, spawn tick, removal tick, item]`: kind 0 pig, 1 item, 2 armor
    /// stand.
    spawns: Vec<[f64; 10]>,
    frames: Vec<DripleafFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct DripleafFrame {
    leaf: u32,
    scheduled: bool,
    /// 每个实体 `[x, y, z, 状态]`，坐标是原始位；状态 0 在空中、1 已拿走、2 着地。
    ///
    /// Each entity `[x, y, z, flag]` as raw bits; the flag is 0 airborne, 1 gone, 2 on the
    /// ground.
    entities: Vec<[i64; 4]>,
    /// `[音效, 音源, x, y, z, 音量, 音高]`，只有 `BLOCKS` 音源。
    ///
    /// `[sound, source, x, y, z, volume, pitch]`, `BLOCKS` sources only.
    sounds: Vec<[i64; 7]>,
    /// 这一刻的游戏事件，写法见 [`super::game_event_line`]。
    ///
    /// This tick's game events, written as [`super::game_event_line`].
    game_events: Vec<String>,
    level_seed: i64,
}

impl DripleafCase {
    fn level(&self) -> MobLevel {
        let mut level = MobLevel {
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
        };
        level.game_event_listeners.observed = Some(Vec::new());
        level
    }
}

/// 照官方一侧的构造：`snapTo(x, y, z, 0, 0)`、`setDeltaMovement`、`RandomSource.create(11 + i)`。
///
/// Built like the official side: `snapTo(x, y, z, 0, 0)`, `setDeltaMovement` and
/// `RandomSource.create(11 + i)`.
fn spawn(world: &mut World<'_>, index: usize, spawn: &[f64; 10]) -> i32 {
    let position = Vec3::new(spawn[1], spawn[2], spawn[3]);
    let delta = Vec3::new(spawn[4], spawn[5], spawn[6]);
    let kind = spawn[0] as i32;
    let entity = match kind {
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
        _ => Entity::by_mob_type(MobType::ArmorStand, position),
    };
    let id = world.spawn_entity(entity);
    world.with_entity_mut(id, &mut |entity| {
        entity.random = JavaRandom::new(11 + index as i64);
        entity.position = position;
        entity.old_position = position;
        entity.delta = delta;
        entity.y_rot = 0.0;
        // 无 AI 的猪不 `travel`，官方一侧开场就 `setOnGround(true)`。
        // A pig without AI never `travel`s; the official side starts it `setOnGround(true)`.
        entity.on_ground = kind == 0;
        if let EntityKind::Item(item) = &mut entity.kind {
            item.pickup_delay = 40;
        }
    });
    id
}

impl Report {
    pub(super) fn replay_dripleaf(&mut self, case: &DripleafCase) {
        self.cases += 1;
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(case.start_time);
        let mut ids: Vec<Option<i32>> = vec![None; case.spawns.len()];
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
                }
                effects.extend(world.drain_effects());
            }
            let game_events: Vec<String> = level
                .game_event_listeners
                .observed
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default()
                .into_iter()
                .map(|(event, at, context)| game_event_line(event, at, &context))
                .collect();
            let level_seed = level.random.source().seed();
            let world = World::new(&mut level, &mut ticks);
            let leaf = world.block_state(LEAF);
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
                            if entity.on_ground { 2 } else { 0 },
                        ],
                        None => [0, 0, 0, 1],
                    }
                })
                .collect();
            let ours = DripleafFrame {
                leaf: leaf.0,
                scheduled: world.has_scheduled_tick(LEAF, leaf.block()),
                entities,
                sounds: pressure_plate::block_sounds(&effects),
                game_events,
                level_seed,
            };
            if &ours != expected {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            self.steps += 1;
        }
        // 覆盖检查：有信号的那一题官方的叶子一直平着，别的题都一路倒到 `FULL` 又复位过。
        // Coverage: in the powered scene the official leaf stays level; in the others it goes
        // all the way to `FULL` and back.
        let tilts: Vec<Tilt> = case
            .frames
            .iter()
            .map(|frame| BlockState(frame.leaf).get(TILT))
            .collect();
        let full = tilts.contains(&Tilt::Full);
        // 站着不动的猪在复位的同一刻又把叶子压晃，所以 `FULL` 之后不一定看得到 `NONE`。
        // A pig that stays put wobbles the leaf again in the tick it resets, so `NONE` may never
        // show after `FULL`.
        let reset = tilts
            .windows(2)
            .any(|pair| pair[0] == Tilt::Full && pair[1] != Tilt::Full);
        let level = tilts.iter().all(|&tilt| tilt == Tilt::None);
        let covered = if case.name == "dripleaf_powered" {
            level
        } else {
            full && reset
        };
        if !covered {
            self.mismatch(format!(
                "{}: the official leaf went through {:?}",
                case.name,
                {
                    let mut seen = tilts.clone();
                    seen.dedup();
                    seen
                }
            ));
        }
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}
