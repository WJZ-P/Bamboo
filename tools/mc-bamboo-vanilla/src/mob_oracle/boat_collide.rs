//! 实体移动撞船的对拍：`Entity.collide` 的 `getEntityCollisions` 用默认的 `canCollideWith`，
//! 船 `canBeCollidedWith` 恒为真，所以掉落物落在船顶、平射的烟花停在船的侧面再爆炸。
//! 反过来，服务端自己移动的船用 `canVehicleCollide`，从牛头顶掉下来落在牛背上；静止计时里的
//! 快乐恶魂 `canBeCollidedWith` 为真，掉落物落在它头顶，没有静止计时就穿过去。
//! 官方侧场景见 `MobOracle.playBoatCollide`；两侧都不滤事件和声音。
//!
//! Oracle replays for entities moving into boats: `Entity.collide`'s `getEntityCollisions`
//! uses the default `canCollideWith`, and boats always answer `canBeCollidedWith`, so an item
//! lands on top of a boat and a level rocket stops at the boat's side before exploding. The
//! other way round, a boat the server moves uses `canVehicleCollide` and lands on the back of a
//! cow it drops onto; a happy ghast on its still timeout answers `canBeCollidedWith`, so an item
//! lands on its head, and falls through it otherwise. The reference scene is
//! `MobOracle.playBoatCollide`; neither side filters events or sounds.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BoatCollideCase {
    name: String,
    /// 每刻 `[x, y, z, dx, dy, dz, 着地, 已移除]`，浮点是原始位。
    /// Per tick `[x, y, z, dx, dy, dz, on ground, removed]`, floats as raw bits.
    frames: Vec<[i64; 8]>,
    /// `刻:事件|有无来源|方块状态@x,y,z`。 / `tick:event|has-source|state@x,y,z`.
    events: Vec<String>,
    /// `[刻, 声音, 来源, x, y, z, 音量, 音高]`，浮点是原始位。
    /// `[tick, sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 8]>,
    /// 跑完之后实体随机源的下一个 `nextInt`。 / The entity random's next `nextInt` after the run.
    next_random: i32,
}

impl Report {
    /// 先放会动的实体、再放挡路的船 / 牛 / 快乐恶魂（编号和官方一样），只 tick 前者，跑 40 刻。
    ///
    /// Spawns the moving entity, then the boat, cow or happy ghast in its way (ids as in
    /// vanilla), and ticks only the former, for 40 ticks.
    pub(super) fn replay_boat_collide(&mut self, case: &BoatCollideCase) {
        use mc_bamboo_blocks::{
            BlockTicks, Effect, World,
            entity::{
                Entity, JavaRandom,
                firework_rocket::{FireworkShoot, FireworkShot},
                mob::MobType,
            },
        };
        use mc_bamboo_data::{blocks, items, registries::entity_type as ids};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let firework = name.ends_with("_firework");
        let onto_cow = name.ends_with("_onto_cow");
        let ghast = name.contains("_happy_ghast");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        level
            .entities
            .set_entity_seeds(mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED);
        for x in -4_i32..=20 {
            for z in -4_i32..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let uid = {
            let mut world = World::new(&mut level, &mut ticks);
            let uid = if firework {
                world.spawn_firework(&FireworkShot {
                    position: Vec3::new(0.5, 64.3, 0.5),
                    owner: None,
                    owner_uuid: None,
                    item: ItemStack::new(items::FIREWORK_ROCKET, 1),
                    shot_at_angle: true,
                    attached_to_target: None,
                    shoot: Some(FireworkShoot {
                        direction: Vec3::new(1.0, 0.0, 0.0),
                        power: 1.6,
                        uncertainty: 1.0,
                    }),
                })
            } else if onto_cow {
                let uid =
                    world.spawn_entity(Entity::boat(ids::OAK_BOAT, Vec3::new(5.5, 67.0, 0.5)));
                world.with_entity_mut(uid, &mut |e| e.random = JavaRandom::new(4242));
                uid
            } else {
                let uid = world.spawn_entity(Entity::ground_item_with_delta(
                    Vec3::new(5.5, if ghast { 70.0 } else { 67.0 }, 0.5),
                    ItemStack::new(items::STONE, 1),
                    Vec3::default(),
                ));
                world.with_entity_mut(uid, &mut |e| {
                    e.random = JavaRandom::new(4242);
                    e.delta = Vec3::default();
                });
                uid
            };
            let at = Vec3::new(5.5, 64.0, 0.5);
            if onto_cow {
                world.spawn_entity(Entity::by_mob_type(MobType::Cow, at));
            } else if ghast {
                let mut happy = Entity::by_mob_type(MobType::HappyGhast, at);
                if name.ends_with("_still")
                    && let Some(mob) = happy.kind.mob_mut()
                {
                    mob.happy_ghast.set_still_timeout(10);
                }
                world.spawn_entity(happy);
            } else {
                world.spawn_entity(Entity::boat(ids::OAK_BOAT, at));
            }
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
            frames.push(entity.as_ref().map_or([0, 0, 0, 0, 0, 0, 0, 1], |e| {
                [
                    e.position.x.to_bits() as i64,
                    e.position.y.to_bits() as i64,
                    e.position.z.to_bits() as i64,
                    e.delta.x.to_bits() as i64,
                    e.delta.y.to_bits() as i64,
                    e.delta.z.to_bits() as i64,
                    i64::from(e.on_ground),
                    i64::from(e.removed),
                ]
            }));
        }
        self.steps += case.frames.len();
        for (index, (ours, official)) in frames.iter().zip(&case.frames).enumerate() {
            if ours != official {
                let show = |bits: &[i64; 8]| {
                    (
                        [0, 1, 2, 3, 4, 5].map(|i| f64::from_bits(bits[i] as u64)),
                        bits[6],
                        bits[7],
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
