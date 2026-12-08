//! 实体贴着蜂蜜块侧面往下滑的逐刻对拍：盔甲架（出声 / 静音 / 贴墙慢慢起步 / 半腰撞墙）、掉落物、
//! TNT、矿车和船贴着蜂蜜墙掉下来，一路滑到地面。只 tick 这一个实体，逐刻比位置、速度、摔落距离、
//! 着地和是否移除，全部声音、实体事件、游戏事件（带来源）和世界随机源。官方一侧见
//! `MobOracle.playHoney`，两侧都不滤声音和事件。
//!
//! Tick-by-tick comparison of entities sliding down the side of honey blocks: armor stands
//! (audible, silent, starting slowly against the wall and thrown into it halfway up), an item,
//! TNT, a minecart and a boat drop along a honey wall and slide to the floor. Only that entity
//! ticks; compares the position, velocity, fall distance, ground and removed flags, every sound,
//! entity event, game event (with its source) and the level random per tick. The official side is
//! `MobOracle.playHoney`; neither side filters sounds or events.

use mc_bamboo_blocks::{
    BlockState, BlockTicks, Effect, World,
    entity::{
        Entity, EntityKind, JavaRandom,
        minecart::MinecartKind,
        mob::{MobEvent, MobType},
    },
};
use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{items, registries::entity_type as ids, sounds};
use mc_bamboo_protocol::item::ItemStack;
use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HoneyCase {
    name: String,
    first_id: i32,
    start_time: i64,
    blocks: Vec<[i32; 4]>,
    /// `[种类, x, y, z, dx, dy, dz, 静音]`：种类 0 盔甲架、1 物品、2 TNT、3 矿车、4 船。
    ///
    /// `[kind, x, y, z, dx, dy, dz, silent]`: kind 0 armor stand, 1 item, 2 TNT, 3 minecart,
    /// 4 boat.
    spawn: [f64; 8],
    frames: Vec<HoneyFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct HoneyFrame {
    /// `[x, y, z, dx, dy, dz, 摔落距离, 着地, 已移除]`，浮点是原始位。
    ///
    /// `[x, y, z, dx, dy, dz, fall distance, on ground, removed]`, floats as raw bits.
    entity: [i64; 9],
    /// `[声音, 音源, x, y, z, 音量, 音高]`，浮点是原始位。
    ///
    /// `[sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 7]>,
    entity_events: Vec<i32>,
    /// 写法见 [`super::game_event_line`]。 / Written as [`super::game_event_line`].
    game_events: Vec<String>,
    level_seed: i64,
}

/// 照官方一侧的构造：`snapTo(x, y, z, 0, 0)`、`setDeltaMovement`、`RandomSource.create(11)`。
///
/// Built like the official side: `snapTo(x, y, z, 0, 0)`, `setDeltaMovement` and
/// `RandomSource.create(11)`.
fn spawn(world: &mut World<'_>, spawn: &[f64; 8]) -> i32 {
    let position = Vec3::new(spawn[1], spawn[2], spawn[3]);
    let delta = Vec3::new(spawn[4], spawn[5], spawn[6]);
    let silent = spawn[7] != 0.0;
    let mut entity = match spawn[0] as i32 {
        1 => Entity::ground_item_with_delta(position, ItemStack::new(items::STONE, 1), delta),
        2 => {
            let mut tnt = Entity::primed_tnt(position, 0.0);
            if let EntityKind::Tnt(data) = &mut tnt.kind {
                data.fuse = 200;
            }
            tnt
        }
        3 => Entity::minecart(MinecartKind::Rideable, position),
        4 => Entity::boat(ids::OAK_BOAT, position),
        _ => Entity::by_mob_type(MobType::ArmorStand, position),
    };
    match &mut entity.kind {
        EntityKind::Mob(mob) => mob.silent = silent,
        EntityKind::Item(item) => {
            item.silent = silent;
            item.pickup_delay = 40;
        }
        EntityKind::Minecart(cart) => cart.silent = silent,
        EntityKind::Boat(boat) => boat.silent = silent,
        _ => {}
    }
    let id = world.spawn_entity(entity);
    world.with_entity_mut(id, &mut |entity| {
        entity.random = JavaRandom::new(11);
        entity.position = position;
        entity.old_position = position;
        entity.delta = delta;
        entity.y_rot = 0.0;
    });
    id
}

fn sound_row(
    sound: i32,
    source: sounds::SoundSource,
    at: Vec3,
    volume: f32,
    pitch: f32,
) -> [i64; 7] {
    [
        i64::from(sound),
        i64::from(source.id()),
        at.x.to_bits() as i64,
        at.y.to_bits() as i64,
        at.z.to_bits() as i64,
        i64::from(volume.to_bits() as i32),
        i64::from(pitch.to_bits() as i32),
    ]
}

impl Report {
    pub(super) fn replay_honey(&mut self, case: &HoneyCase) {
        self.cases += 1;
        let mut level = super::arrow_deflect::projectile_level(case.first_id);
        level.blocks = case
            .blocks
            .iter()
            .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
            .collect();
        level.game_event_listeners.observed = Some(Vec::new());
        let mut ticks = BlockTicks::default();
        ticks.set_time(case.start_time);
        let uid = {
            let mut world = World::new(&mut level, &mut ticks);
            let uid = spawn(&mut world, &case.spawn);
            let _ = world.drain_effects();
            uid
        };
        let _ = level.entities.take_spawn_snapshots();
        let _ = level.entities.take_mob_events();
        let mut last: Option<Entity> = None;
        let mut slid = false;
        for (index, expected) in case.frames.iter().enumerate() {
            let tick = index as i64 + 1;
            ticks.set_time(case.start_time + tick);
            let effects = {
                let mut world = World::new(&mut level, &mut ticks);
                if let Some(kept) = world.tick_one_entity_kept(uid) {
                    last = Some(kept);
                }
                world.drain_effects()
            };
            // 生物自己的声音和实体事件走生物事件，别的走世界效果；这一刻只有一个实体，两边各按
            // 发出顺序排，先生物事件。
            // A mob's own sounds and entity events are mob events, the rest are world effects;
            // with one entity per tick, each keeps its order, mob events first.
            let mut sounds_heard = Vec::new();
            let mut entity_events = Vec::new();
            for (_, mob_events) in level.entities.take_mob_events() {
                for event in mob_events {
                    match event {
                        MobEvent::Sound {
                            sound,
                            volume,
                            pitch,
                            position,
                            hostile,
                            ..
                        } => {
                            let source = if hostile {
                                sounds::HOSTILE
                            } else {
                                sounds::NEUTRAL
                            };
                            sounds_heard.push(sound_row(
                                i32::from(sounds::sound_event(sound)),
                                source,
                                position,
                                volume,
                                pitch,
                            ));
                        }
                        MobEvent::EntityEvent { event } => entity_events.push(i32::from(event)),
                        _ => {}
                    }
                }
            }
            for effect in &effects {
                match *effect {
                    Effect::Sound {
                        sound,
                        source,
                        x,
                        y,
                        z,
                        volume,
                        pitch,
                        ..
                    } => sounds_heard.push(sound_row(
                        sound,
                        source,
                        Vec3::new(x, y, z),
                        volume,
                        pitch,
                    )),
                    Effect::EntityEvent { event, .. } => entity_events.push(i32::from(event)),
                    _ => {}
                }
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
            let entity = level.entities.get(uid).or_else(|| last.clone());
            let row = entity.as_ref().map_or([0, 0, 0, 0, 0, 0, 0, 0, 1], |e| {
                [
                    e.position.x.to_bits() as i64,
                    e.position.y.to_bits() as i64,
                    e.position.z.to_bits() as i64,
                    e.delta.x.to_bits() as i64,
                    e.delta.y.to_bits() as i64,
                    e.delta.z.to_bits() as i64,
                    e.fall_distance.to_bits() as i64,
                    i64::from(e.on_ground),
                    i64::from(e.removed),
                ]
            });
            let ours = HoneyFrame {
                entity: row,
                sounds: sounds_heard,
                entity_events,
                game_events,
                level_seed: level.random.source().seed(),
            };
            slid |= expected.entity[7] == 0
                && expected.entity[6] == 0
                && f64::from_bits(expected.entity[4] as u64) < -0.1;
            self.steps += 1;
            if &ours != expected {
                let show = |bits: &[i64; 9]| {
                    (
                        [0, 1, 2, 3, 4, 5, 6].map(|i| f64::from_bits(bits[i] as u64)),
                        bits[7],
                        bits[8],
                    )
                };
                self.mismatch(format!(
                    "{} tick {tick}: official {:?} {:?}, bamboo {:?} {:?}",
                    case.name,
                    show(&expected.entity),
                    (
                        &expected.sounds,
                        &expected.entity_events,
                        &expected.game_events,
                        expected.level_seed
                    ),
                    show(&ours.entity),
                    (
                        &ours.sounds,
                        &ours.entity_events,
                        &ours.game_events,
                        ours.level_seed
                    ),
                ));
            }
        }
        // 覆盖检查：官方的实体真的滑过——在空中往下走得比 0.1 快，摔落距离却是 0（每刻都被清掉）。
        // Coverage: the official entity really slid: airborne and falling faster than 0.1, yet
        // with no fall distance (it is reset every tick).
        if !slid {
            self.mismatch(format!(
                "{}: the official entity never slid down the honey",
                case.name
            ));
        }
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}
