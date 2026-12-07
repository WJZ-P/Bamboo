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
    /// `刻:伤害位:受伤时间:受伤方向:火刻数:已移除:引信`（不是 TNT 矿车时引信记 -1）。
    /// `tick:damageBits:hurtTime:hurtDir:fireTicks:removed:fuse` (fuse -1 unless a TNT cart).
    frames: Vec<String>,
    /// `[刻, 声音, 来源, x, y, z, 音量, 音高]`，坐标和浮点都是原始位。
    /// `[tick, sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 8]>,
    /// `刻:事件@x,y,z`。 / `tick:event@x,y,z`.
    events: Vec<String>,
    /// `[物品, 数量, x, y, z, dx, dy, dz]`，浮点是原始位。
    /// `[item, count, x, y, z, dx, dy, dz]`, floats as raw bits.
    drops: Vec<[i64; 8]>,
    /// 跑完之后实体随机数的下一个 `nextLong`。
    /// The entity random's next `nextLong` after the run.
    next_random: i64,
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
        let silent = name.ends_with("_silent");
        let minecart = name.starts_with("minecart_");
        let tnt = name.contains("_tnt_");
        let wide = name.ends_with("_wide");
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
        if wide {
            level
                .blocks
                .insert(BlockPos::new(3, 64, 0), BlockState(blocks::LAVA));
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
            let at = Vec3::new(if wide { 4.0 } else { 4.5 }, 64.0, 0.5);
            let mut entity = if minecart {
                use mc_bamboo_blocks::entity::minecart::MinecartKind;
                Entity::minecart(
                    if tnt {
                        MinecartKind::Tnt
                    } else {
                        MinecartKind::Rideable
                    },
                    at,
                )
            } else {
                Entity::boat(kind, at)
            };
            match &mut entity.kind {
                EntityKind::Boat(data) => {
                    data.invulnerable = invulnerable;
                    data.silent = silent;
                    if let Some(chest) = data.chest.as_mut() {
                        chest.items[0] = ItemStack::new(items::DIAMOND, 3);
                        chest.items[4] = ItemStack::new(items::STONE, 20);
                    }
                }
                EntityKind::Minecart(data) => {
                    data.invulnerable = invulnerable;
                    data.silent = silent;
                }
                _ => {}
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
            let (damage, hurt_time, hurt_dir, fuse) = match &kept.kind {
                EntityKind::Boat(data) => (data.damage, data.hurt_time, data.hurt_dir, -1),
                EntityKind::Minecart(data) => (
                    data.damage,
                    data.hurt_time,
                    data.hurt_dir,
                    if tnt { data.fuse } else { -1 },
                ),
                _ => (0.0, 0, 0, -1),
            };
            frames.push(format!(
                "{tick}:{}:{hurt_time}:{hurt_dir}:{}:{}:{fuse}",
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
        let mut next_random = level
            .entities
            .get(boat)
            .or_else(|| last.clone())
            .map(|e| e.random);
        let next_random = next_random.as_mut().map_or(0, |random| random.next_long());
        self.steps += 1;
        if next_random != case.next_random {
            self.mismatch(format!(
                "{name} next random: official {}, bamboo {next_random}",
                case.next_random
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ItemEnvironmentCase {
    name: String,
    /// `刻:血量:火刻数:已移除@x,y,z`。 / `tick:health:fireTicks:removed@x,y,z`.
    frames: Vec<String>,
    /// `[刻, 声音, 来源, x, y, z, 音量, 音高]`，坐标和浮点都是原始位。
    /// `[tick, sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 8]>,
    /// `刻:事件@x,y,z`。 / `tick:event@x,y,z`.
    events: Vec<String>,
    /// 跑完之后实体随机数的下一个 `nextLong`。
    /// The entity random's next `nextLong` after the run.
    next_random: i64,
}

impl Report {
    /// 一块圆石泡在一格岩浆里，只 tick 物品 4 刻；`_tenth` 从第 9 刻开始数，`_silent` 的物品静音。
    /// 官方侧场景见 `MobOracle.playItemEnvironment`。
    ///
    /// A cobblestone item sitting in one lava cell; only the item ticks, for 4 ticks. `_tenth`
    /// starts counting from tick 9 and `_silent` mutes the item. The reference scene is
    /// `MobOracle.playItemEnvironment`.
    pub(super) fn replay_item_environment(&mut self, case: &ItemEnvironmentCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, EntityKind, JavaRandom},
        };
        use mc_bamboo_data::{blocks, items};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let tenth = name.ends_with("_tenth");
        let silent = name.ends_with("_silent");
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
        level
            .blocks
            .insert(BlockPos::new(4, 64, 0), BlockState(blocks::LAVA));
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let item = {
            let mut world = World::new(&mut level, &mut ticks);
            let uid = world.spawn_entity(Entity::ground_item_with_delta(
                Vec3::new(4.5, 64.0, 0.5),
                ItemStack::new(items::COBBLESTONE, 1),
                Vec3::default(),
            ));
            world.with_entity_mut(uid, &mut |e| {
                e.random = JavaRandom::new(7);
                e.delta = Vec3::default();
                if tenth {
                    e.tick_count = 9;
                }
                if let EntityKind::Item(ground) = &mut e.kind {
                    ground.silent = silent;
                }
            });
            let _ = world.drain_effects();
            uid
        };
        level.game_event_listeners.observed = Some(Vec::new());
        let mut frames = Vec::new();
        let mut sounds = Vec::new();
        let mut events = Vec::new();
        let mut last: Option<Entity> = None;
        for tick in 1..=4_i64 {
            ticks.set_time(1000 + tick);
            let mut world = World::new(&mut level, &mut ticks);
            if let Some(kept) = world.tick_one_entity_kept(item) {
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
            let Some(kept) = level.entities.get(item).or_else(|| last.clone()) else {
                break;
            };
            let health = match &kept.kind {
                EntityKind::Item(data) => data.health,
                _ => 0,
            };
            frames.push(format!(
                "{tick}:{health}:{}:{}@{},{},{}",
                kept.remaining_fire_ticks,
                kept.removed,
                egg::SpawnEggDataCase::java_double(kept.position.x),
                egg::SpawnEggDataCase::java_double(kept.position.y),
                egg::SpawnEggDataCase::java_double(kept.position.z),
            ));
        }
        let mut next_random = level
            .entities
            .get(item)
            .or_else(|| last.clone())
            .map(|e| e.random);
        let next_random = next_random.as_mut().map_or(0, |random| random.next_long());
        for (what, official, bamboo) in [
            (
                "frames",
                format!("{:?}", case.frames),
                format!("{frames:?}"),
            ),
            (
                "sounds",
                format!("{:?}", case.sounds),
                format!("{sounds:?}"),
            ),
            (
                "events",
                format!("{:?}", case.events),
                format!("{events:?}"),
            ),
            (
                "next random",
                case.next_random.to_string(),
                next_random.to_string(),
            ),
        ] {
            self.steps += 1;
            if official != bamboo {
                self.mismatch(format!(
                    "{name} {what}: official {official}, bamboo {bamboo}"
                ));
            }
        }
    }
}
