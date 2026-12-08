//! `Entity.move` 末尾 `applyMovementEmissionAndPlaySound` 的对拍：潜影盒开盖推水里的船和铁轨上的
//! 矿车、活塞推水里的船（载具是 `MovementEmission.EVENTS`），以及烟花自己的移动（`ALL`）：贴地滑、
//! 顺着梯子往上飞、水里平射，`_silent` 的烟花静音；活塞推悬在空气上的恼鬼（`tickCount % 4 == 0`
//! 那一推发 `FLAP`，`_odd` 那一推不发）。官方侧场景见 `MobOracle.playMovementEmission`；两侧都不滤事件和声音。
//!
//! Oracle replays for the `applyMovementEmissionAndPlaySound` at the end of `Entity.move`: an
//! opening shulker box pushing a boat in water and a minecart on rails, a piston pushing a boat in
//! water (vehicles are `MovementEmission.EVENTS`), and a firework's own move (`ALL`) sliding along
//! the ground, climbing a ladder shaft and shot level under water, muted for `_silent` rockets,
//! and a piston pushing a vex hovering over air (the push on `tickCount % 4 == 0` posts `FLAP`,
//! the `_odd` push does not).
//! The reference scene is
//! `MobOracle.playMovementEmission`; neither side filters events or sounds.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MovementEmissionCase {
    name: String,
    /// 每刻 `[x, y, z, 已移除]`，坐标是原始位。
    /// Per tick `[x, y, z, removed]`, coordinates as raw bits.
    frames: Vec<[i64; 4]>,
    /// `刻:事件|有无来源|方块状态@x,y,z`。 / `tick:event|has-source|state@x,y,z`.
    events: Vec<String>,
    /// `[刻, 声音, 来源, x, y, z, 音量, 音高]`，浮点是原始位。
    /// `[tick, sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 8]>,
    /// 跑完之后实体随机源的下一个 `nextInt`。 / The entity random's next `nextInt` after the run.
    next_random: i32,
}

impl Report {
    /// 每刻先 tick 唯一的实体，再 tick 方块实体，跑 40 刻。
    ///
    /// Each tick runs the only entity, then the block entities, for 40 ticks.
    pub(super) fn replay_movement_emission(&mut self, case: &MovementEmissionCase) {
        use mc_bamboo_blocks::{
            BlockTicks, Effect, PistonMoving, ShulkerBoxEntity, World,
            entity::{
                Entity, EntityKind, JavaRandom,
                firework_rocket::{FireworkShoot, FireworkShot},
                minecart::MinecartKind,
            },
            state::{FACING, RAIL_SHAPE, RailShape},
        };
        use mc_bamboo_core::Direction;
        use mc_bamboo_data::{blocks, items, registries::entity_type as ids};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let silent = name.ends_with("_silent");
        let scene = name.trim_end_matches("_silent");
        let lid = scene.contains("_lid_");
        let piston = scene.contains("_piston_");
        let boat = scene.ends_with("_boat");
        let cart = scene.ends_with("_minecart");
        let vex = scene.contains("_vex");
        let slide = scene.ends_with("_slide");
        let ladder = scene.ends_with("_ladder");
        let swim = scene.ends_with("_swim");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        level
            .entities
            .set_entity_seeds(mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED);
        for x in -4_i32..=60 {
            for z in -4_i32..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
                if boat && (1..=8).contains(&x) && z.abs() <= 2 {
                    level
                        .blocks
                        .insert(BlockPos::new(x, 64, z), BlockState(blocks::WATER));
                }
                if swim && z.abs() <= 2 {
                    for y in 64..=66 {
                        level
                            .blocks
                            .insert(BlockPos::new(x, y, z), BlockState(blocks::WATER));
                    }
                }
            }
        }
        if cart {
            for x in 1..=8 {
                level.blocks.insert(
                    BlockPos::new(x, 64, 0),
                    BlockState(blocks::RAIL).with(RAIL_SHAPE, RailShape::EastWest),
                );
            }
        }
        if ladder {
            for y in 64..=100 {
                level
                    .blocks
                    .insert(BlockPos::new(0, y, 0), BlockState(blocks::LADDER));
            }
        }
        let source = BlockPos::new(0, 64, 0);
        let lid_state = BlockState(blocks::SHULKER_BOX).with(FACING, Direction::East);
        let moving_state = BlockState(blocks::MOVING_PISTON).with(FACING, Direction::East);
        if lid {
            level.blocks.insert(source, lid_state);
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let uid = {
            let mut world = World::new(&mut level, &mut ticks);
            if lid {
                world.set_block_entity(Box::new(ShulkerBoxEntity::new(source)));
            }
            let uid = if boat || cart {
                let mut entity = if boat {
                    let x = if piston { 1.1 } else { 1.72 };
                    Entity::boat(ids::OAK_BOAT, Vec3::new(x, 64.5, 0.5))
                } else {
                    Entity::minecart(MinecartKind::Rideable, Vec3::new(1.6, 64.0625, 0.5))
                };
                match &mut entity.kind {
                    EntityKind::Boat(data) => data.move_dist = 0.7,
                    EntityKind::Minecart(data) => data.move_dist = 0.7,
                    _ => {}
                }
                let uid = world.spawn_entity(entity);
                world.with_entity_mut(uid, &mut |e| e.random = JavaRandom::new(4242));
                uid
            } else if vex {
                let mut entity = Entity::by_mob_type(
                    mc_bamboo_blocks::entity::mob::MobType::Vex,
                    Vec3::new(1.1, 64.5, 0.5),
                );
                entity.with_mob(|_, mob| {
                    mob.no_ai = true;
                    mob.no_gravity = true;
                });
                let uid = world.spawn_entity(entity);
                world.with_entity_mut(uid, &mut |e| e.random = JavaRandom::new(4242));
                uid
            } else {
                let start = if slide {
                    Vec3::new(0.5, 64.3, 0.5)
                } else if ladder {
                    Vec3::new(0.5, 64.1, 0.5)
                } else {
                    Vec3::new(0.5, 65.0, 0.5)
                };
                let direction = if slide {
                    Vec3::new(1.0, -0.15, 0.0)
                } else {
                    Vec3::new(1.0, 0.0, 0.0)
                };
                let uid = world.spawn_firework(&FireworkShot {
                    position: start,
                    owner: None,
                    owner_uuid: None,
                    item: ItemStack::new(items::FIREWORK_ROCKET, 1),
                    shot_at_angle: !ladder,
                    attached_to_target: None,
                    shoot: (!ladder).then_some(FireworkShoot {
                        direction,
                        power: 1.6,
                        uncertainty: 1.0,
                    }),
                });
                world.with_entity_mut(uid, &mut |e| {
                    if let EntityKind::FireworkRocket(rocket) = &mut e.kind {
                        rocket.silent = silent;
                    }
                });
                uid
            };
            let _ = world.drain_effects();
            uid
        };
        let _ = level.entities.take_spawn_snapshots();
        level.game_event_listeners.observed = Some(Vec::new());
        // 恼鬼要活塞第二刻才碰到：`_vex` 早一刻起推，让那一推落在 `tickCount % 4 == 0` 上。
        // The piston reaches the vex on its second tick: `_vex` starts a tick early so that
        // push lands on `tickCount % 4 == 0`.
        let trigger = if cart {
            5
        } else if vex && !scene.ends_with("_odd") {
            19
        } else {
            20
        };
        let mut frames = Vec::new();
        let mut events = Vec::new();
        let mut sounds = Vec::new();
        let mut last: Option<Entity> = None;
        for tick in 1..=case.frames.len() as i64 {
            ticks.set_time(1000 + tick);
            if piston && tick == trigger {
                level.blocks.insert(source, moving_state);
            }
            let effects = {
                let mut world = World::new(&mut level, &mut ticks);
                if let Some(kept) = world.tick_one_entity_kept(uid) {
                    last = Some(kept);
                }
                if lid && tick == trigger {
                    world.with_block_entity::<ShulkerBoxEntity, _>(source, |lid, _| {
                        lid.trigger_event(1, 1)
                    });
                }
                if piston && tick == trigger {
                    world.set_block_entity(Box::new(PistonMoving::from_facts(
                        source,
                        BlockState(blocks::STONE),
                        Direction::East.id() as u8,
                        true,
                        false,
                        0,
                        0,
                    )));
                }
                // 活塞只推两刻（进度 0.5、1.0），不跑收尾。
                // The piston pushes for two ticks (progress 0.5 and 1.0) and never finishes.
                if lid || piston && (tick == trigger || tick == trigger + 1) {
                    world.tick_block_entities();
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
            frames.push(entity.as_ref().map_or([0, 0, 0, 1], |e| {
                [
                    e.position.x.to_bits() as i64,
                    e.position.y.to_bits() as i64,
                    e.position.z.to_bits() as i64,
                    i64::from(e.removed),
                ]
            }));
        }
        self.steps += case.frames.len();
        for (index, (ours, official)) in frames.iter().zip(&case.frames).enumerate() {
            if ours != official {
                let show = |bits: &[i64; 4]| {
                    (
                        f64::from_bits(bits[0] as u64),
                        f64::from_bits(bits[1] as u64),
                        f64::from_bits(bits[2] as u64),
                        bits[3],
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
