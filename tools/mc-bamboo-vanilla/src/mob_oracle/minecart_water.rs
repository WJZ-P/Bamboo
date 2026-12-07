//! 矿车和水的对拍：`updateFluidInteraction` 的 `isInWater()`（下一刻起改旧行为的重力、限速和
//! 减速）、刚进水的 `doWaterSplashEffect`，以及着火的矿车在原地 `applyEffectsFromBlocks` 里碰到水
//! 或淋雨时 `clearFire` 并放灭火声。官方侧场景见 `MobOracle.playMinecartWater`；两侧都不滤事件和
//! 声音。
//!
//! Oracle replays for minecarts and water: `updateFluidInteraction`'s `isInWater()` (which
//! switches the old behaviour's gravity, speed cap and slowdown from the next tick on), the
//! `doWaterSplashEffect` on entering water, and a burning cart clearing its fire with the
//! extinguish sound when a stationary `applyEffectsFromBlocks` touches water or rain. The
//! reference scene is `MobOracle.playMinecartWater`; neither side filters events or sounds.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MinecartWaterCase {
    name: String,
    /// 每刻 `[x, y, z, dx, dy, dz, 在水里, 火刻数, 已移除]`，浮点是原始位。
    /// Per tick `[x, y, z, dx, dy, dz, in water, fire ticks, removed]`, floats as raw bits.
    frames: Vec<[i64; 9]>,
    /// `刻:事件|有无来源|方块状态@x,y,z`。 / `tick:event|has-source|state@x,y,z`.
    events: Vec<String>,
    /// `[刻, 声音, 来源, x, y, z, 音量, 音高]`，浮点是原始位。
    /// `[tick, sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 8]>,
    /// 跑完之后实体随机源的下一个 `nextInt`。 / The entity random's next `nextInt` after the run.
    next_random: i32,
}

impl Report {
    /// 只 tick 唯一的矿车，跑 40 刻。
    ///
    /// Only the cart ticks, for 40 ticks.
    pub(super) fn replay_minecart_water(&mut self, case: &MinecartWaterCase) {
        use mc_bamboo_blocks::{
            BlockTicks, Effect, World,
            entity::{Entity, EntityKind, JavaRandom, minecart::MinecartKind},
            state::{RAIL_SHAPE, RailShape, WATERLOGGED},
        };
        use mc_bamboo_data::blocks;

        self.cases += 1;
        let name = case.name.as_str();
        let fall = name.contains("_fall");
        let rail = name.contains("_rail");
        let rain = name.contains("_rain_");
        let burning = name.contains("_burning");
        let silent = name.ends_with("_silent");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        level
            .entities
            .set_entity_seeds(mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED);
        level.facts.raining = rain;
        for x in -4_i32..=40 {
            for z in -4_i32..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                if fall && (2..=12).contains(&x) && z.abs() <= 2 {
                    for y in 64..=66 {
                        level
                            .blocks
                            .insert(BlockPos::new(x, y, z), BlockState(blocks::WATER));
                    }
                }
            }
            if rail {
                level.blocks.insert(
                    BlockPos::new(x, 64, 0),
                    BlockState(blocks::RAIL)
                        .with(RAIL_SHAPE, RailShape::EastWest)
                        .with(WATERLOGGED, x >= 6),
                );
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let uid = {
            let mut world = World::new(&mut level, &mut ticks);
            let (at, delta) = if fall {
                (Vec3::new(4.5, 69.0, 0.5), Vec3::new(0.1, 0.0, 0.0))
            } else if rail {
                (Vec3::new(1.5, 64.0625, 0.5), Vec3::new(0.5, 0.0, 0.0))
            } else {
                (Vec3::new(0.5, 64.0, 0.5), Vec3::default())
            };
            let mut entity = Entity::minecart(MinecartKind::Rideable, at);
            entity.delta = delta;
            if burning {
                entity.remaining_fire_ticks = 100;
            }
            if let EntityKind::Minecart(cart) = &mut entity.kind {
                cart.silent = silent;
            }
            let uid = world.spawn_entity(entity);
            world.with_entity_mut(uid, &mut |e| e.random = JavaRandom::new(4242));
            let _ = world.drain_effects();
            uid
        };
        let _ = level.entities.take_spawn_snapshots();
        level.game_event_listeners.observed = Some(Vec::new());
        let mut frames = Vec::new();
        let mut events = Vec::new();
        let mut sounds = Vec::new();
        let mut last: Option<Entity> = None;
        for tick in 1..=case.frames.len() as i64 {
            ticks.set_time(1000 + tick);
            let effects = {
                let mut world = World::new(&mut level, &mut ticks);
                if let Some(kept) = world.tick_one_entity_kept(uid) {
                    last = Some(kept);
                }
                world.drain_effects()
            };
            for effect in effects {
                if let Effect::Sound {
                    sound,
                    source,
                    x,
                    y,
                    z,
                    volume,
                    pitch,
                    ..
                } = effect
                {
                    sounds.push([
                        tick,
                        i64::from(sound),
                        i64::from(source.id()),
                        x.to_bits() as i64,
                        y.to_bits() as i64,
                        z.to_bits() as i64,
                        i64::from(volume.to_bits()),
                        i64::from(pitch.to_bits()),
                    ]);
                }
            }
            for (event, at, context) in level
                .game_event_listeners
                .observed
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default()
            {
                events.push(format!(
                    "{tick}:{}|{}|{}@{},{},{}",
                    event.full_name(),
                    u8::from(context.source_entity.is_some()),
                    context.affected_state.map_or(-1, |state| state.0 as i64),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                ));
            }
            let entity = level.entities.get(uid).or_else(|| last.clone());
            frames.push(entity.as_ref().map_or([0, 0, 0, 0, 0, 0, 0, 0, 1], |e| {
                [
                    e.position.x.to_bits() as i64,
                    e.position.y.to_bits() as i64,
                    e.position.z.to_bits() as i64,
                    e.delta.x.to_bits() as i64,
                    e.delta.y.to_bits() as i64,
                    e.delta.z.to_bits() as i64,
                    i64::from(e.in_water),
                    i64::from(e.remaining_fire_ticks),
                    i64::from(e.removed),
                ]
            }));
        }
        self.steps += case.frames.len();
        for (index, (ours, official)) in frames.iter().zip(&case.frames).enumerate() {
            if ours != official {
                let show = |bits: &[i64; 9]| {
                    (
                        [0, 1, 2, 3, 4, 5].map(|i| f64::from_bits(bits[i] as u64)),
                        bits[6],
                        bits[7],
                        bits[8],
                    )
                };
                self.mismatch(format!(
                    "{name} tick {}: official {:?}, bamboo {:?}",
                    index + 1,
                    show(official),
                    show(ours)
                ));
                break;
            }
        }
        if events != case.events {
            self.mismatch(format!(
                "{name} events: official {:?}, bamboo {events:?}",
                case.events
            ));
        }
        if sounds != case.sounds {
            self.mismatch(format!(
                "{name} sounds: official {:?}, bamboo {sounds:?}",
                case.sounds
            ));
        }
        let next = level
            .entities
            .get(uid)
            .or_else(|| last.clone())
            .map(|e| e.random.clone().next_int());
        if next != Some(case.next_random) {
            self.mismatch(format!(
                "{name} next random: official {}, bamboo {next:?}",
                case.next_random
            ));
        }
    }
}
