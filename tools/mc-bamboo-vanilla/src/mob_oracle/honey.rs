//! 只 tick 一个实体的逐刻对拍，三类场景共用：
//! - `honey_*`：实体贴着蜂蜜块侧面往下滑。盔甲架（出声 / 静音 / 贴墙慢慢起步 / 半腰撞墙）、掉落物、
//!   TNT、矿车和船贴着蜂蜜墙掉下来，一路滑到地面（官方 `MobOracle.playHoney`）；
//! - `fluid_entity_*`：点燃的 TNT 掉进流动的水里、泡在流动的岩浆里，末影之眼往上飞进流动的水层
//!   （官方 `MobOracle.playFluidEntity`）；
//! - `item_fire_*`：着火的掉落物掉进细雪（开 / 关 `mobGriefing`），不着火的掉落物横跨水和火
//!   （官方 `MobOracle.playItemFire`），另外逐刻比剩余着火刻数。
//!
//! 逐刻比位置、速度、摔落距离、着地和是否移除，全部声音、实体事件、游戏事件（带来源）和世界随机源；
//! 两侧都不滤声音和事件。
//!
//! Tick-by-tick comparisons where only one entity ticks, shared by three families:
//! - `honey_*`: entities sliding down the side of honey blocks. Armor stands (audible, silent,
//!   starting slowly against the wall and thrown into it halfway up), an item, TNT, a minecart and
//!   a boat drop along a honey wall and slide to the floor (`MobOracle.playHoney`);
//! - `fluid_entity_*`: primed TNT dropped into flowing water or sitting in flowing lava, and an
//!   eye of ender flying up into a flowing water layer (`MobOracle.playFluidEntity`);
//! - `item_fire_*`: a burning item dropped into powder snow (with `mobGriefing` on and off) and an
//!   unlit item straddling water and fire (`MobOracle.playItemFire`), also comparing the remaining
//!   fire ticks per tick.
//!
//! Compares the position, velocity, fall distance, ground and removed flags, every sound, entity
//! event, game event (with its source) and the level random per tick; neither side filters sounds
//! or events.

use mc_bamboo_blocks::{
    BlockState, BlockTicks, Effect, World,
    entity::{
        Entity, EntityKind, JavaRandom, eye_of_ender,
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
    /// 在该刻之前替换的方块，格式为 `[刻, x, y, z, 状态]`。
    /// Block replacements before a tick, as `[tick, x, y, z, state]`.
    #[serde(default)]
    block_changes: Vec<[i32; 5]>,
    /// `[种类, x, y, z, dx, dy, dz, 静音]`：种类 0 盔甲架、1 物品、2 TNT、3 矿车、4 船、5 末影之眼。
    ///
    /// `[kind, x, y, z, dx, dy, dz, silent]`: kind 0 armor stand, 1 item, 2 TNT, 3 minecart,
    /// 4 boat, 5 eye of ender.
    spawn: [f64; 8],
    /// 末影之眼 `signalTo` 的目标点。 / The eye of ender's `signalTo` target.
    #[serde(default)]
    target: Option<[f64; 3]>,
    /// 开场的剩余着火刻数。 / Remaining fire ticks at the start.
    #[serde(default)]
    fire_ticks: i32,
    /// `item_fire_*`：每刻结束时的剩余着火刻数。 / `item_fire_*`: remaining fire ticks after each tick.
    #[serde(default)]
    fire: Option<Vec<i32>>,
    /// 每刻的冻结值，和存档的 `TicksFrozen` 比。
    /// Frozen ticks per tick, compared against the saved `TicksFrozen`.
    #[serde(default)]
    frozen: Option<Vec<i32>>,
    /// `rider_splash_*`：划船的玩家。 / `rider_splash_*`: the player paddling the boat.
    #[serde(default)]
    rider: Option<RiderCase>,
    frames: Vec<HoneyFrame>,
}

/// 船上的玩家：uid、有没有缓降，官方每刻 `doTick` 之后速度 y 的原始位。
///
/// The player in the boat: uid, whether slow falling, and the raw bits of the official velocity y
/// after each `doTick`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RiderCase {
    uid: i32,
    slow_falling: bool,
    y: Vec<i64>,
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

/// 照官方一侧的构造：`snapTo(x, y, z, 0, 0)`、`setDeltaMovement`、`RandomSource.create(11)`，
/// 末影之眼再用这个随机源 `signalTo(target)`。
///
/// Built like the official side: `snapTo(x, y, z, 0, 0)`, `setDeltaMovement` and
/// `RandomSource.create(11)`; an eye of ender then runs `signalTo(target)` on that random.
fn spawn(world: &mut World<'_>, spawn: &[f64; 8], target: Option<[f64; 3]>) -> i32 {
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
        5 => eye_of_ender::entity(position, ItemStack::new(items::ENDER_EYE, 1)),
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
        if let (EntityKind::EyeOfEnder(eye), Some([x, y, z])) = (&mut entity.kind, target) {
            eye.signal_to(position, Vec3::new(x, y, z), &mut entity.random);
        }
    });
    id
}

pub(super) fn sound_row(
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
        level.rules.mob_griefing = !case.name.ends_with("_no_grief");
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
            let uid = spawn(&mut world, &case.spawn, case.target);
            world.with_entity_mut(uid, &mut |entity| {
                entity.remaining_fire_ticks = case.fire_ticks;
                if let Some(rider) = &case.rider {
                    entity.passengers.push(rider.uid);
                }
            });
            let _ = world.drain_effects();
            uid
        };
        // 船上的玩家：服务端速度是游戏层骑乘那一套算的（`rideTick` 清零再 `doTick` 的 `travel`），
        // 船由客户端驱动，每刻 tick 之前挪到下一处，和官方一侧一样从 y 起点每刻降 0.5 到 62.5。
        // The player in the boat: its server velocity comes from the game layer's riding code
        // (`rideTick` zeroes it, then `doTick`'s `travel`); the boat is client driven and moved
        // before each tick, dropping 0.5 a tick from the start down to 62.5, as on the official side.
        let rider_delta = case
            .rider
            .as_ref()
            .map(|rider| mc_bamboo_game::replay_riding_travel_delta(rider.slow_falling));
        let boat_y = |tick: i64| (case.spawn[2] - 0.5 * tick as f64).max(62.5);
        if let (Some(rider), Some(delta)) = (&case.rider, rider_delta) {
            let mut view =
                super::bat::player_view(rider.uid, [case.spawn[1], case.spawn[2], case.spawn[3]]);
            view.delta = delta;
            level.players = vec![view];
            level
                .entities
                .with_mut(uid, |boat| boat.position.y = boat_y(1));
        }
        let _ = level.entities.take_spawn_snapshots();
        let _ = level.entities.take_mob_events();
        let mut last: Option<Entity> = None;
        let mut slid = false;
        for (index, expected) in case.frames.iter().enumerate() {
            let tick = index as i64 + 1;
            ticks.set_time(case.start_time + tick);
            for &[at, x, y, z, state] in &case.block_changes {
                if i64::from(at) == tick {
                    level
                        .blocks
                        .insert(BlockPos::new(x, y, z), BlockState(state as u32));
                }
            }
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
            if let (Some(rider), Some(delta)) = (&case.rider, rider_delta) {
                if rider.y.get(index) != Some(&(delta.y.to_bits() as i64)) {
                    self.mismatch(format!(
                        "{} tick {tick}: official rider velocity y {:?}, bamboo {}",
                        case.name,
                        rider.y.get(index).map(|&bits| f64::from_bits(bits as u64)),
                        delta.y
                    ));
                }
                level
                    .entities
                    .with_mut(uid, |boat| boat.position.y = boat_y(tick + 1));
            }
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
            if let Some(fire) = &case.fire {
                let ours = entity.as_ref().map_or(0, |e| e.remaining_fire_ticks);
                if fire.get(index) != Some(&ours) {
                    self.mismatch(format!(
                        "{} tick {tick}: official fire ticks {:?}, bamboo {ours}",
                        case.name,
                        fire.get(index)
                    ));
                }
            }
            if let Some(frozen) = &case.frozen {
                use mc_bamboo_blocks::archive;
                use mc_bamboo_game::entity_tracking::{Snapshot, pairing_metadata};
                use mc_bamboo_protocol::packet::play::EntityData;

                let (stored, synced, reloaded) = entity.as_ref().map_or((0, 0, 0), |entity| {
                    let row = entity.clone().split();
                    let tag =
                        archive::write_entity(&row).expect("the scenario entity can be saved");
                    let stored = match archive::field(&tag, "TicksFrozen") {
                        Some(mc_bamboo_nbt::Tag::Int(ticks)) => *ticks,
                        _ => 0,
                    };
                    let frozen_data = |row: &mc_bamboo_blocks::entity::EntityRow| {
                        pairing_metadata(&Snapshot::of(&row.public))
                            .into_iter()
                            .find_map(|data| match data {
                                EntityData::TicksFrozen(ticks) => Some(ticks),
                                _ => None,
                            })
                            .unwrap_or_default()
                    };
                    let restored = archive::read_entity(&tag, entity.id)
                        .expect("the saved entity can be decoded")
                        .expect("the saved entity type exists");
                    (stored, frozen_data(&row), frozen_data(&restored))
                });
                if frozen.get(index) != Some(&stored) || stored != synced || stored != reloaded {
                    self.mismatch(format!(
                        "{} tick {tick}: official frozen ticks {:?}, bamboo saved {stored}, synced {synced}, reloaded {reloaded}",
                        case.name,
                        frozen.get(index)
                    ));
                }
            }
            let ours = HoneyFrame {
                entity: row,
                sounds: sounds_heard,
                entity_events,
                game_events,
                level_seed: level.random.source().seed(),
            };
            slid |= if case.frozen.is_some() {
                let extinguish = i64::from(sounds::sound_event(
                    "minecraft:entity.generic.extinguish_fire",
                ));
                expected.sounds.iter().any(|sound| sound[0] == extinguish)
            } else if case.name.starts_with("item_fire") || case.rider.is_some() {
                // 官方一侧已经查过这一族的覆盖（`playItemFire`），这里只要它跑过。
                // The official side checked this family's coverage (`playItemFire`).
                true
            } else if case.name.starts_with("honey") {
                expected.entity[7] == 0
                    && expected.entity[6] == 0
                    && f64::from_bits(expected.entity[4] as u64) < -0.1
            } else if case.spawn[0] == 5.0 {
                !expected.sounds.is_empty()
            } else {
                expected.entity[3] != 0
            };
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
        // 覆盖检查。蜂蜜：官方的实体真的滑过——在空中往下走得比 0.1 快，摔落距离却是 0（每刻都被
        // 清掉）。流体：末影之眼进水时溅过水；TNT 从静止起步，有过 x 方向的速度（只能来自水流 /
        // 岩浆流）。
        // Coverage. Honey: the official entity really slid: airborne and falling faster than 0.1,
        // yet with no fall distance (it is reset every tick). Fluids: the eye of ender splashed
        // into water; the TNT, starting still, had some x velocity (only a current gives it).
        if !slid {
            self.mismatch(format!(
                "{}: the official entity never showed what the scene is about",
                case.name
            ));
        }
        println!("{}: {} ticks", case.name, case.frames.len());
    }
}
