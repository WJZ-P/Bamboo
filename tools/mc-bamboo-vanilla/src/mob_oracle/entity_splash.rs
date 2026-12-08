//! 非生物入水的对拍：`Entity.updateFluidInteraction` 刚碰到水时的 `doWaterSplashEffect`（音量按自己的
//! 速度、`GENERIC_SPLASH`、粒子随机数、`SPLASH`），掉落物着火时碰到水或淋雨灭火并放灭火声。
//! 官方侧场景见 `MobOracle.playEntitySplash`；两侧都不滤事件和声音。
//!
//! Oracle replays for non-living entities entering water: the `doWaterSplashEffect` of
//! `Entity.updateFluidInteraction` (volume from the entity's own speed, `GENERIC_SPLASH`, the
//! particle draws, `SPLASH`), and a burning item put out by water or rain with the extinguish
//! sound. The reference scene is `MobOracle.playEntitySplash`; neither side filters events or
//! sounds.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct EntitySplashCase {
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
    /// 只 tick 唯一的实体，跑 40 刻。
    ///
    /// Only the entity ticks, for 40 ticks.
    pub(super) fn replay_entity_splash(&mut self, case: &EntitySplashCase) {
        use mc_bamboo_blocks::{
            BlockTicks, Effect, World,
            entity::{
                Entity, EntityKind, JavaRandom,
                mob::{MobEvent, MobType},
            },
        };
        use mc_bamboo_data::{blocks, items, registries::entity_type as ids};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let boat = name.contains("_boat");
        let cow = name.contains("_cow");
        let zombie = name.contains("_zombie");
        let fast = name.ends_with("_fast");
        let rain = name.contains("_rain_");
        let burning = name.contains("_burning");
        let silent = name.ends_with("_silent");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        level
            .entities
            .set_entity_seeds(mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED);
        level.facts.raining = rain;
        for x in -4_i32..=20 {
            for z in -4_i32..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                if !rain && (2..=12).contains(&x) && z.abs() <= 2 {
                    for y in 64..=66 {
                        level
                            .blocks
                            .insert(BlockPos::new(x, y, z), BlockState(blocks::WATER));
                    }
                }
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let uid = {
            let mut world = World::new(&mut level, &mut ticks);
            let (mut entity, delta) = if cow || zombie {
                let kind = if cow { MobType::Cow } else { MobType::Zombie };
                let y = if fast { 94.0 } else { 69.0 };
                let mut mob = Entity::by_mob_type(kind, Vec3::new(4.5, y, 0.5));
                mob.with_mob(|_, mob| mob.persistence_required = true);
                (mob, Vec3::default())
            } else if boat {
                (
                    Entity::boat(ids::OAK_BOAT, Vec3::new(4.5, 69.0, 0.5)),
                    Vec3::new(0.1, 0.0, 0.0),
                )
            } else if rain {
                (
                    Entity::ground_item_with_delta(
                        Vec3::new(0.5, 64.0, 0.5),
                        ItemStack::new(items::STONE, 1),
                        Vec3::default(),
                    ),
                    Vec3::default(),
                )
            } else {
                (
                    Entity::ground_item_with_delta(
                        Vec3::new(3.5, 69.0, 0.5),
                        ItemStack::new(items::STONE, 1),
                        Vec3::new(0.1, 0.0, 0.0),
                    ),
                    Vec3::new(0.1, 0.0, 0.0),
                )
            };
            if burning {
                entity.remaining_fire_ticks = 100;
            }
            match &mut entity.kind {
                EntityKind::Item(item) => item.silent = silent,
                EntityKind::Boat(boat) => boat.silent = silent,
                _ => {}
            }
            let uid = world.spawn_entity(entity);
            world.with_entity_mut(uid, &mut |e| {
                e.random = JavaRandom::new(4242);
                e.delta = delta;
            });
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
            // 生物自己的声音是生物事件，别的声音是世界效果；同一刻里两边各按发出顺序排。
            // A mob's own sounds are mob events, the rest are world effects; within a tick each
            // keeps its own order.
            for (_, mob_events) in level.entities.take_mob_events() {
                for event in mob_events {
                    if let MobEvent::Sound {
                        sound,
                        volume,
                        pitch,
                        position,
                        hostile,
                        ..
                    } = event
                    {
                        let source = if hostile {
                            mc_bamboo_data::sounds::HOSTILE
                        } else {
                            mc_bamboo_data::sounds::NEUTRAL
                        };
                        sounds.push([
                            tick,
                            i64::from(mc_bamboo_data::sounds::sound_event(sound)),
                            i64::from(source.id()),
                            position.x.to_bits() as i64,
                            position.y.to_bits() as i64,
                            position.z.to_bits() as i64,
                            i64::from(volume.to_bits()),
                            i64::from(pitch.to_bits()),
                        ]);
                    }
                }
            }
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
