//! 船受环境伤害的对拍：岩浆（`lavaHurt`，每刻两次，成功时放 `GENERIC_BURN`）和着火
//! （`baseTick` 的 `hurtServer(onFire, 1)`）都走 `VehicleEntity.hurtServer`。官方侧场景见
//! `MobOracle.playBoatEnvironment`；只 tick 船。
//!
//! Oracle replays for a boat taking environmental damage: lava (`lavaHurt`, twice a tick,
//! `GENERIC_BURN` on success) and fire (`baseTick`'s `hurtServer(onFire, 1)`) both go through
//! `VehicleEntity.hurtServer`. The reference scene is `MobOracle.playBoatEnvironment`; only the
//! boat ticks.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BoatEnvironmentCase {
    name: String,
    /// `刻:伤害位:受伤时间:受伤方向:火刻数:已移除`。
    /// `tick:damageBits:hurtTime:hurtDir:fireTicks:removed`.
    frames: Vec<String>,
    /// `[刻, 声音, 来源, x, y, z, 音量, 音高]`，坐标和浮点都是原始位。
    /// `[tick, sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 8]>,
    /// `刻:事件@x,y,z`。 / `tick:event@x,y,z`.
    events: Vec<String>,
    /// `[物品, 数量, x, y, z, dx, dy, dz]`，浮点是原始位。
    /// `[item, count, x, y, z, dx, dy, dz]`, floats as raw bits.
    drops: Vec<[i64; 8]>,
}

impl Report {
    /// 一条船（或装了东西的运输船）泡在一格岩浆里，或者带 40 刻火站在石头上；只 tick 船 2 刻。
    ///
    /// A boat (or a loaded chest boat) sitting in one lava cell, or standing on stone with 40
    /// fire ticks; only the boat ticks, for 2 ticks.
    pub(super) fn replay_boat_environment(&mut self, case: &BoatEnvironmentCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, EntityKind, JavaRandom},
        };
        use mc_bamboo_data::{blocks, items, registries::entity_type as ids};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let lava = name.contains("_lava");
        let chest = name.contains("_chest_");
        let invulnerable = name.ends_with("_invulnerable");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        level
            .entities
            .set_entity_seeds(mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED);
        for x in -4..=8 {
            for z in -4..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::STONE));
            }
        }
        if lava {
            level
                .blocks
                .insert(BlockPos::new(4, 64, 0), BlockState(blocks::LAVA));
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let boat = {
            let mut world = World::new(&mut level, &mut ticks);
            let kind = if chest {
                ids::OAK_CHEST_BOAT
            } else {
                ids::OAK_BOAT
            };
            let mut entity = Entity::boat(kind, Vec3::new(4.5, 64.0, 0.5));
            if let EntityKind::Boat(data) = &mut entity.kind {
                data.invulnerable = invulnerable;
                if let Some(chest) = data.chest.as_mut() {
                    chest.items[0] = ItemStack::new(items::DIAMOND, 3);
                    chest.items[4] = ItemStack::new(items::STONE, 20);
                }
            }
            if !lava {
                entity.remaining_fire_ticks = 40;
            }
            let uid = world.spawn_entity(entity);
            world.with_entity_mut(uid, &mut |e| e.random = JavaRandom::new(7));
            let _ = world.drain_effects();
            uid
        };
        level.game_event_listeners.observed = Some(Vec::new());
        let mut frames = Vec::new();
        let mut sounds = Vec::new();
        let mut events = Vec::new();
        let mut last: Option<Entity> = None;
        for tick in 1..=2_i64 {
            ticks.set_time(1000 + tick);
            let mut world = World::new(&mut level, &mut ticks);
            if let Some(kept) = world.tick_one_entity_kept(boat) {
                last = Some(kept);
            }
            for effect in world.drain_effects() {
                if let mc_bamboo_blocks::Effect::Sound {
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
            let Some(kept) = level.entities.get(boat).or_else(|| last.clone()) else {
                break;
            };
            let (damage, hurt_time, hurt_dir) = match &kept.kind {
                EntityKind::Boat(data) => (data.damage, data.hurt_time, data.hurt_dir),
                _ => (0.0, 0, 0),
            };
            frames.push(format!(
                "{tick}:{}:{hurt_time}:{hurt_dir}:{}:{}",
                damage.to_bits() as i32,
                kept.remaining_fire_ticks,
                kept.removed,
            ));
        }
        let drops: Vec<[i64; 8]> = World::new(&mut level, &mut ticks)
            .live_entities()
            .into_iter()
            .filter_map(|e| match &e.kind {
                EntityKind::Item(item) => Some([
                    i64::from(item.stack.item),
                    i64::from(item.stack.count),
                    e.position.x.to_bits() as i64,
                    e.position.y.to_bits() as i64,
                    e.position.z.to_bits() as i64,
                    e.delta.x.to_bits() as i64,
                    e.delta.y.to_bits() as i64,
                    e.delta.z.to_bits() as i64,
                ]),
                _ => None,
            })
            .collect();
        self.steps += 1;
        if frames != case.frames {
            self.mismatch(format!(
                "{name} frames: official {:?}, bamboo {frames:?}",
                case.frames
            ));
        }
        self.steps += 1;
        if sounds != case.sounds {
            self.mismatch(format!(
                "{name} sounds: official {:?}, bamboo {sounds:?}",
                case.sounds
            ));
        }
        self.steps += 1;
        if events != case.events {
            self.mismatch(format!(
                "{name} events: official {:?}, bamboo {events:?}",
                case.events
            ));
        }
        self.steps += 1;
        if drops != case.drops {
            self.mismatch(format!(
                "{name} drops: official {:?}, bamboo {drops:?}",
                case.drops
            ));
        }
    }
}
