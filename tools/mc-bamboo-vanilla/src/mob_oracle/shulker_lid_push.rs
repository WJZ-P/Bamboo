//! 潜影贝开壳推非生物的对拍：`Shulker.onPeekAmountChange` 对扫过那一段里不是潜影贝、没开
//! `noPhysics` 的实体都 `move(MoverType.SHULKER, ...)`。目标有静止的箭（悬空、插在地板里、插在
//! 南边方块里被推出来后掉下去）、烟花、雪球、小火球、展示框和末影水晶。官方侧场景见
//! `MobOracle.playShulkerLidPush`；两侧都不滤事件和声音。
//!
//! Oracle replays for a shulker lid pushing non-living entities: `Shulker.onPeekAmountChange`
//! calls `move(MoverType.SHULKER, ...)` on every entity in the swept slab that is not a shulker
//! and has no `noPhysics`. Targets are still arrows (in the air, stuck in the floor, and stuck in
//! the southern block until pushed out and dropping), a firework, a snowball, a small fireball,
//! an item frame and an end crystal. The reference scene is `MobOracle.playShulkerLidPush`;
//! neither side filters events or sounds.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ShulkerLidPushCase {
    name: String,
    /// `刻:开合位:已移除:插着@x,y,z|dx,dy,dz`，坐标和速度是原始位；不是箭时「插着」记 -1。
    ///
    /// `tick:peekBits:removed:inGround@x,y,z|dx,dy,dz` with raw-bit coordinates and velocity;
    /// `inGround` is -1 unless the target is an arrow.
    frames: Vec<String>,
    /// `[刻, 声音, 来源, x, y, z, 音量, 音高]`，浮点是原始位。
    /// `[tick, sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 8]>,
    /// `刻:事件@x,y,z`。 / `tick:event@x,y,z`.
    events: Vec<String>,
    /// 还在的新实体 `[类型, x, y, z]`，坐标是原始位。
    /// Spawned entities still present, `[type, x, y, z]` with raw-bit coordinates.
    spawned: Vec<[i64; 4]>,
    /// 跑完之后目标实体随机源的下一个 `nextLong`。
    /// The target random's next `nextLong` after the run.
    next_random: i64,
}

impl Report {
    /// 潜影贝在 (0, 64, 0) 贴西墙、不跑 AI、开合原始值 100；每刻先 tick 潜影贝，再 tick 目标
    /// （展示框不 tick），跑 30 刻。
    ///
    /// The shulker sits at (0, 64, 0) on the west wall without AI and with raw peek 100; each tick
    /// runs the shulker, then the target (the frame does not tick), for 30 ticks.
    pub(super) fn replay_shulker_lid_push(&mut self, case: &ShulkerLidPushCase) {
        use mc_bamboo_blocks::{
            BlockTicks, Effect, World,
            entity::{
                Entity, EntityKind, JavaRandom,
                firework_rocket::FireworkShot,
                mob::{MobType, shulker},
                small_fireball::FireballShot,
                thrown_egg::{EggShot, ThrowableKind},
            },
        };
        use mc_bamboo_core::Direction;
        use mc_bamboo_data::{blocks, items};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let kind = name.trim_start_matches("shulker_lid_push_");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        level
            .entities
            .set_entity_seeds(mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED);
        for x in -4..=6 {
            for z in -3..=3 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        level
            .blocks
            .insert(BlockPos::new(-1, 64, 0), BlockState(blocks::STONE));
        if matches!(kind, "arrow_wall" | "item_frame") {
            level
                .blocks
                .insert(BlockPos::new(1, 64, 1), BlockState(blocks::STONE));
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let at = Vec3::new(1.3, 64.4, 0.5);
        let (shulker_id, target) = {
            let mut world = World::new(&mut level, &mut ticks);
            let mut entity = Entity::by_mob_type(MobType::Shulker, Vec3::new(0.5, 64.0, 0.5));
            entity.position = shulker::snap(entity.position);
            entity.old_position = entity.position;
            if let Some(mob) = entity.kind.mob_mut() {
                mob.no_ai = true;
                mob.shulker.attach_face = Direction::West;
                mob.shulker.peek = 100;
            }
            let shulker_id = world.spawn_entity(entity);
            world.with_entity_mut(shulker_id, &mut |e| e.random = JavaRandom::new(401));
            let target = match kind {
                "arrow" | "arrow_floor" | "arrow_wall" => {
                    let position = match kind {
                        "arrow_floor" => Vec3::new(1.3, 63.95, 0.5),
                        "arrow_wall" => Vec3::new(1.3, 64.4, 1.05),
                        _ => at,
                    };
                    let mut arrow = Entity::arrow(position);
                    if let EntityKind::Arrow(data) = &mut arrow.kind {
                        data.no_gravity = kind == "arrow";
                    }
                    world.spawn_entity(arrow)
                }
                "firework" => world.spawn_firework(&FireworkShot {
                    position: at,
                    owner: None,
                    owner_uuid: None,
                    item: ItemStack::new(items::FIREWORK_ROCKET, 1),
                    shot_at_angle: true,
                    attached_to_target: None,
                    shoot: None,
                }),
                "snowball" => {
                    let mut snowball = Entity::thrown_egg(&EggShot {
                        position: at,
                        direction: Vec3::default(),
                        power: 0.0,
                        uncertainty: 0.0,
                        projectile: ThrowableKind::Snowball,
                        source_movement: None,
                        owner: None,
                        owner_uuid: None,
                        item: ItemStack::new(items::SNOWBALL, 1),
                    });
                    if let EntityKind::Egg(data) = &mut snowball.kind {
                        data.no_gravity = true;
                    }
                    world.spawn_entity(snowball)
                }
                "small_fireball" => world.spawn_small_fireball(&FireballShot {
                    position: at,
                    direction: Vec3::default(),
                    shoot: None,
                    owner: None,
                    owner_uuid: None,
                    item: ItemStack::empty(),
                    rotation: None,
                }),
                "item_frame" => world.spawn_entity(Entity::item_frame(
                    BlockPos::new(1, 64, 0),
                    Direction::North,
                    false,
                )),
                "end_crystal" => world.spawn_entity(Entity::new(
                    EntityKind::EndCrystal(Box::default()),
                    Vec3::new(2.5, 64.0, 0.5),
                )),
                _ => {
                    self.mismatch(format!("{name}: unknown target"));
                    return;
                }
            };
            world.with_entity_mut(target, &mut |e| {
                e.delta = Vec3::default();
                e.random = JavaRandom::new(11);
                if let EntityKind::FireworkRocket(rocket) = &mut e.kind {
                    rocket.lifetime = 100;
                }
            });
            let _ = world.drain_effects();
            (shulker_id, target)
        };
        let ticks_target = kind != "item_frame";
        level.game_event_listeners.observed = Some(Vec::new());
        let mut frames = Vec::new();
        let mut sounds = Vec::new();
        let mut events = Vec::new();
        let mut last: Option<Entity> = None;
        let mut seen: Option<Entity> = None;
        for tick in 1..=30_i64 {
            ticks.set_time(1000 + tick);
            {
                let mut world = World::new(&mut level, &mut ticks);
                if world.entity(shulker_id).is_some_and(|e| !e.removed) {
                    let _ = world.tick_one_entity_kept(shulker_id);
                }
                if ticks_target
                    && world.entity(target).is_some_and(|e| !e.removed)
                    && let Some(kept) = world.tick_one_entity_kept(target)
                {
                    last = Some(kept);
                }
                for effect in world.drain_effects() {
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
            }
            for (event, at, _) in level
                .game_event_listeners
                .observed
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default()
            {
                events.push(format!(
                    "{tick}:{}@{},{},{}",
                    event.full_name(),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                ));
            }
            let peek = level
                .entities
                .get(shulker_id)
                .and_then(|e| e.kind.mob().map(|mob| mob.shulker.current_peek))
                .unwrap_or(0.0);
            // 被移除的目标照官方记它最后的位置和速度。
            // A removed target keeps its last position and velocity, as on the official side.
            let present = level.entities.get(target).filter(|e| !e.removed);
            let removed = present.is_none();
            if let Some(entity) = present.or_else(|| last.take()) {
                seen = Some(entity);
            }
            frames.push(match &seen {
                Some(e) => {
                    let in_ground = match &e.kind {
                        EntityKind::Arrow(arrow) => i32::from(arrow.in_ground),
                        _ => -1,
                    };
                    format!(
                        "{tick}:{}:{removed}:{in_ground}@{},{},{}|{},{},{}",
                        peek.to_bits() as i32,
                        e.position.x.to_bits() as i64,
                        e.position.y.to_bits() as i64,
                        e.position.z.to_bits() as i64,
                        e.delta.x.to_bits() as i64,
                        e.delta.y.to_bits() as i64,
                        e.delta.z.to_bits() as i64,
                    )
                }
                None => format!("{tick}:{}:true:-1@missing", peek.to_bits() as i32),
            });
        }
        let spawned: Vec<[i64; 4]> = level
            .entities
            .iter()
            .filter(|e| !e.removed && e.id != target && e.id != shulker_id)
            .map(|e| {
                [
                    i64::from(e.kind.entity_type()),
                    e.position.x.to_bits() as i64,
                    e.position.y.to_bits() as i64,
                    e.position.z.to_bits() as i64,
                ]
            })
            .collect();
        let next_random = seen.map_or(0, |e| e.random.clone().next_long());

        self.steps += case.frames.len();
        for (index, (ours, official)) in frames.iter().zip(&case.frames).enumerate() {
            if ours != official {
                self.mismatch(format!(
                    "{name} tick {}: official {official}, bamboo {ours}",
                    index + 1
                ));
                break;
            }
        }
        if frames.len() != case.frames.len() {
            self.mismatch(format!(
                "{name} frame count: official {}, bamboo {}",
                case.frames.len(),
                frames.len()
            ));
        }
        if sounds != case.sounds {
            self.mismatch(format!(
                "{name} sounds: official {:?}, bamboo {sounds:?}",
                case.sounds
            ));
        }
        if events != case.events {
            self.mismatch(format!(
                "{name} events: official {:?}, bamboo {events:?}",
                case.events
            ));
        }
        if spawned != case.spawned {
            self.mismatch(format!(
                "{name} spawned: official {:?}, bamboo {spawned:?}",
                case.spawned
            ));
        }
        if next_random != case.next_random {
            self.mismatch(format!(
                "{name} next random: official {}, bamboo {next_random}",
                case.next_random
            ));
        }
    }
}
