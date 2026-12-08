//! 投掷物打载具的对拍：雪球、鸡蛋、末影珍珠、附魔之瓶、小火球、大火球、凋灵之首、龙息火球、
//! 羊驼唾沫、风弹和箭飞向船、矿车、TNT 矿车，以及不 tick 的末影水晶、潜影弹、点燃的 TNT、下落方块
//! 和读档时无重力（`noPhysics`）的盔甲架。
//! 官方侧场景见 `MobOracle.playProjectileVehicle`；只 tick 目标载具和投射物，两侧都不滤事件。
//!
//! Oracle replays for throwables hitting vehicles: snowballs, eggs, ender pearls, experience
//! bottles, small and large fireballs, wither skulls, dragon fireballs, llama spit, wind
//! charges and arrows flying at a boat, a minecart or a TNT minecart, and at a non-ticking end crystal,
//! shulker bullet, primed TNT, falling block or armour stand loaded without gravity (`noPhysics`). The reference scene is
//! `MobOracle.playProjectileVehicle`; only the target vehicle and the projectile tick, and
//! neither side filters events.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectileVehicleCase {
    name: String,
    /// 载具：`刻:伤害位:受伤时间:受伤方向:火刻数:引信:dx,dy,dz`（速度是原始位，不是 TNT 矿车时
    /// 引信记 -1）；移除后 `刻:removed`；别的目标 `刻:present:这一刻有没有 markHurt`。
    ///
    /// Vehicles: `tick:damageBits:hurtTime:hurtDir:fireTicks:fuse:dx,dy,dz` (velocity as raw
    /// bits, fuse -1 unless a TNT cart); `tick:removed` once removed; other targets
    /// `tick:present:markedHurtThisTick`.
    frames: Vec<String>,
    /// `刻:已移除@x,y,z`。 / `tick:removed@x,y,z`.
    projectile: Vec<String>,
    /// `[刻, 声音, 来源, x, y, z, 音量, 音高]`，浮点是原始位。
    /// `[tick, sound, source, x, y, z, volume, pitch]`, floats as raw bits.
    sounds: Vec<[i64; 8]>,
    /// `[事件, x, y, z, 数据]`。 / `[event, x, y, z, data]`.
    level_events: Vec<[i32; 5]>,
    /// `刻:事件@x,y,z`。 / `tick:event@x,y,z`.
    events: Vec<String>,
    /// 还在的新实体 `[类型, x, y, z]`，坐标是原始位。
    /// Spawned entities still present, `[type, x, y, z]` with raw-bit coordinates.
    spawned: Vec<[i64; 4]>,
    /// 主人血量的原始位，没有主人时 -1。 / The owner's health bits, -1 without an owner.
    owner_health: i32,
    /// 目标实体随机数的下一个 `nextLong`（目标被移除时 0）。
    /// The target random's next `nextLong` (0 once the target is removed).
    target_random: i64,
    /// 投射物实体随机数的下一个 `nextLong`。 / The projectile random's next `nextLong`.
    projectile_random: i64,
}

impl Report {
    /// 投射物从 (4.5, 64.2, 3.0) 以 0.8 的速度朝 -z 飞向 (4.5, 64, 1.5) 的目标，跑 4 刻。
    ///
    /// The projectile flies from (4.5, 64.2, 3.0) at 0.8 along -z towards the target at
    /// (4.5, 64, 1.5), for 4 ticks.
    pub(super) fn replay_projectile_vehicle(&mut self, case: &ProjectileVehicleCase) {
        use mc_bamboo_blocks::{
            BlockTicks, Effect, World,
            entity::{
                Entity, EntityKind, JavaRandom,
                dragon_fireball::DragonFireballShot,
                large_fireball::DEFAULT_EXPLOSION_POWER,
                minecart::MinecartKind,
                mob::MobType,
                small_fireball::FireballShot,
                thrown_egg::{EggShot, ThrowableKind},
                wind_charge::{WindChargeShot, WindChargeVariant},
                wither_skull::WitherSkullShot,
            },
        };
        use mc_bamboo_data::{blocks, items, registries::entity_type as ids};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let rest = name.trim_start_matches("projectile_vehicle_");
        let Some((proj_name, target_name)) = rest.rsplit_once('_') else {
            self.mismatch(format!("{name}: unknown case"));
            return;
        };
        // `locked` 前缀：目标 `setPermanentlyInvulnerable(true)`。
        // A `locked` prefix makes the target `setPermanentlyInvulnerable(true)`.
        let (locked, target_name) = match target_name.strip_prefix("locked") {
            Some(target_name) => (true, target_name),
            None => (false, target_name),
        };
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        level
            .entities
            .set_entity_seeds(mc_bamboo_blocks::entity::ENTITY_RANDOM_SEED);
        for x in -4..=10 {
            for z in -4..=7 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::OBSIDIAN));
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let at = Vec3::new(4.5, 64.0, 1.5);
        let (target, owner, proj) = {
            let mut world = World::new(&mut level, &mut ticks);
            let mut entity = match target_name {
                "boat" | "invulnerable" => Entity::boat(ids::OAK_BOAT, at),
                "minecart" => Entity::minecart(MinecartKind::Rideable, at),
                "tnt" => Entity::minecart(MinecartKind::Tnt, at),
                // `new PrimedTnt(TNT, level)` 没有初速。 / `new PrimedTnt(TNT, level)` starts still.
                "primed" => {
                    let mut tnt = Entity::primed_tnt(at, 0.0);
                    tnt.delta = Vec3::default();
                    tnt
                }
                "sand" => Entity::falling_block(BlockPos::new(4, 64, 1), BlockState(blocks::SAND)),
                "bullet" => Entity::new(EntityKind::ShulkerBullet(Box::default()), at),
                // 读档时带 `NoGravity`：`noPhysics` 由读档设上。
                // Loaded with `NoGravity`, which sets `noPhysics` on load.
                "stand" => {
                    let mut stand = Entity::by_mob_type(MobType::ArmorStand, at);
                    let tag = mc_bamboo_nbt::parse_snbt("{Pos:[4.5d,64.0d,1.5d],NoGravity:1b}")
                        .expect("armour stand snbt");
                    if let Err(error) =
                        mc_bamboo_blocks::entity::mob::nbt::load_into(&mut stand, &tag)
                    {
                        self.mismatch(format!("{name}: armour stand load failed: {error:?}"));
                    }
                    stand
                }
                _ => Entity::new(EntityKind::EndCrystal(Box::default()), at),
            };
            match &mut entity.kind {
                EntityKind::Boat(boat) if target_name == "invulnerable" => boat.invulnerable = true,
                EntityKind::FallingBlock(falling) => falling.invulnerable = locked,
                EntityKind::Tnt(tnt) => tnt.invulnerable = locked,
                EntityKind::ShulkerBullet(bullet) => bullet.invulnerable = locked,
                _ => {}
            }
            let target = world.spawn_entity(entity);
            world.with_entity_mut(target, &mut |e| e.random = JavaRandom::new(7));
            let owner_type = match proj_name {
                "small_fireball" if target_name != "invulnerable" => Some(MobType::Blaze),
                "wither_skull" if target_name == "boat" => Some(MobType::Wither),
                "spit" if target_name == "boat" => Some(MobType::Llama),
                "breeze_wind_charge" => Some(MobType::Breeze),
                _ => None,
            };
            let owner = owner_type.map(|mob| {
                let uid = world.spawn_entity(Entity::by_mob_type(mob, Vec3::new(4.5, 64.0, 6.5)));
                world.with_entity_mut(uid, &mut |e| {
                    if let Some(state) = e.kind.mob_mut() {
                        state.no_ai = true;
                        if mob == MobType::Wither {
                            state.health = 100.0;
                        }
                    }
                });
                uid
            });
            let owner_uuid = owner.and_then(|uid| world.entity(uid).map(|e| e.uuid));
            let position = Vec3::new(4.5, 64.2, 3.0);
            let direction = Vec3::new(0.0, 0.0, -1.0);
            let throwable = |projectile, item| {
                Entity::thrown_egg(&EggShot {
                    position,
                    direction,
                    power: 0.0,
                    uncertainty: 0.0,
                    projectile,
                    source_movement: None,
                    owner,
                    owner_uuid,
                    item: ItemStack::new(item, 1),
                })
            };
            let fireball = FireballShot {
                position,
                direction,
                shoot: None,
                owner,
                owner_uuid,
                item: ItemStack::empty(),
                rotation: None,
            };
            let wind_charge = |variant| {
                Entity::wind_charge(&WindChargeShot {
                    position,
                    direction,
                    power: 0.0,
                    uncertainty: 0.0,
                    variant,
                    owner,
                    owner_uuid,
                })
            };
            let proj = match proj_name {
                "snowball" => {
                    world.spawn_entity(throwable(ThrowableKind::Snowball, items::SNOWBALL))
                }
                "egg" => world.spawn_entity(throwable(ThrowableKind::Egg, items::EGG)),
                "pearl" => {
                    world.spawn_entity(throwable(ThrowableKind::EnderPearl, items::ENDER_PEARL))
                }
                "bottle" => world.spawn_entity(throwable(
                    ThrowableKind::ExperienceBottle,
                    items::EXPERIENCE_BOTTLE,
                )),
                "small_fireball" => world.spawn_small_fireball(&fireball),
                "large_fireball" => world.spawn_large_fireball(&fireball, DEFAULT_EXPLOSION_POWER),
                "wither_skull" => world.spawn_entity(Entity::wither_skull(&WitherSkullShot {
                    position,
                    direction,
                    dangerous: false,
                    owner,
                    owner_uuid,
                    owner_y_rot: 0.0,
                    owner_x_rot: 0.0,
                })),
                "dragon_fireball" => {
                    let mut entity = Entity::dragon_fireball(&DragonFireballShot {
                        position,
                        direction,
                        owner,
                        owner_uuid,
                    });
                    entity.y_rot = 0.0;
                    world.spawn_entity(entity)
                }
                "spit" => {
                    let mut spit = Entity::new(EntityKind::LlamaSpit(Box::default()), position);
                    if let EntityKind::LlamaSpit(data) = &mut spit.kind {
                        data.owner = owner;
                        data.owner_uuid = owner_uuid;
                    }
                    world.spawn_entity(spit)
                }
                "wind_charge" => world.spawn_entity(wind_charge(WindChargeVariant::Player)),
                "breeze_wind_charge" => world.spawn_entity(wind_charge(WindChargeVariant::Breeze)),
                "arrow" => world.spawn_entity(Entity::arrow(position)),
                _ => {
                    self.mismatch(format!("{name}: unknown projectile"));
                    return;
                }
            };
            world.with_entity_mut(proj, &mut |e| {
                e.delta = Vec3::new(0.0, 0.0, -0.8);
                e.random = JavaRandom::new(11);
            });
            let _ = world.drain_effects();
            (target, owner, proj)
        };
        let vehicle = matches!(target_name, "boat" | "invulnerable" | "minecart" | "tnt");
        level.game_event_listeners.observed = Some(Vec::new());
        let mut frames = Vec::new();
        let mut projectile = Vec::new();
        let mut sounds = Vec::new();
        let mut level_events = Vec::new();
        let mut events = Vec::new();
        let mut last_proj: Option<Entity> = None;
        let mut hurt_seen = level
            .entities
            .get(target)
            .map_or(0, |entity| entity.split().public.outside_sync.hurt);
        for tick in 1..=4_i64 {
            ticks.set_time(1000 + tick);
            {
                let mut world = World::new(&mut level, &mut ticks);
                if vehicle && world.entity(target).is_some_and(|e| !e.removed) {
                    let _ = world.tick_one_entity_kept(target);
                }
                if world.entity(proj).is_some_and(|e| !e.removed)
                    && let Some(kept) = world.tick_one_entity_kept(proj)
                {
                    last_proj = Some(kept);
                }
                for effect in world.drain_effects() {
                    match effect {
                        Effect::Sound {
                            sound,
                            source,
                            x,
                            y,
                            z,
                            volume,
                            pitch,
                            ..
                        } => sounds.push([
                            tick,
                            i64::from(sound),
                            i64::from(source.id()),
                            x.to_bits() as i64,
                            y.to_bits() as i64,
                            z.to_bits() as i64,
                            i64::from(volume.to_bits()),
                            i64::from(pitch.to_bits()),
                        ]),
                        Effect::LevelEvent {
                            event, pos, data, ..
                        } => level_events.push([event, pos.x, pos.y, pos.z, data]),
                        _ => {}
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
            frames.push(match level.entities.get(target).filter(|e| !e.removed) {
                None => format!("{tick}:removed"),
                Some(entity) => match &entity.kind {
                    EntityKind::Boat(data) => vehicle_frame(
                        tick,
                        &entity,
                        data.damage,
                        data.hurt_time,
                        data.hurt_dir,
                        -1,
                    ),
                    EntityKind::Minecart(data) => vehicle_frame(
                        tick,
                        &entity,
                        data.damage,
                        data.hurt_time,
                        data.hurt_dir,
                        if data.kind() == MinecartKind::Tnt {
                            data.fuse
                        } else {
                            -1
                        },
                    ),
                    _ => {
                        let hurt = entity.clone().split().public.outside_sync.hurt;
                        let marked = u8::from(hurt != hurt_seen);
                        hurt_seen = hurt;
                        format!("{tick}:present:{marked}")
                    }
                },
            });
            let current = level.entities.get(proj).or_else(|| last_proj.clone());
            if let Some(entity) = current {
                projectile.push(format!(
                    "{tick}:{}@{},{},{}",
                    entity.removed,
                    egg::SpawnEggDataCase::java_double(entity.position.x),
                    egg::SpawnEggDataCase::java_double(entity.position.y),
                    egg::SpawnEggDataCase::java_double(entity.position.z),
                ));
            }
        }
        let spawned: Vec<[i64; 4]> = level
            .entities
            .iter()
            .filter(|e| !e.removed && e.id != target && e.id != proj && Some(e.id) != owner)
            .map(|e| {
                [
                    i64::from(e.kind.entity_type()),
                    e.position.x.to_bits() as i64,
                    e.position.y.to_bits() as i64,
                    e.position.z.to_bits() as i64,
                ]
            })
            .collect();
        let owner_health = owner
            .and_then(|uid| level.entities.get(uid))
            .and_then(|e| e.kind.mob().map(|mob| mob.health.to_bits() as i32))
            .unwrap_or(-1);
        let target_random = level
            .entities
            .get(target)
            .filter(|e| !e.removed)
            .map_or(0, |e| e.random.clone().next_long());
        let projectile_random = level
            .entities
            .get(proj)
            .or(last_proj)
            .map_or(0, |e| e.random.clone().next_long());

        let mut check = |what: &str, ok: bool, official: String, ours: String| {
            self.steps += 1;
            if !ok {
                self.mismatch(format!("{name} {what}: official {official}, bamboo {ours}"));
            }
        };
        check(
            "frames",
            frames == case.frames,
            format!("{:?}", case.frames),
            format!("{frames:?}"),
        );
        check(
            "projectile",
            projectile == case.projectile,
            format!("{:?}", case.projectile),
            format!("{projectile:?}"),
        );
        check(
            "sounds",
            sounds == case.sounds,
            format!("{:?}", case.sounds),
            format!("{sounds:?}"),
        );
        check(
            "levelEvents",
            level_events == case.level_events,
            format!("{:?}", case.level_events),
            format!("{level_events:?}"),
        );
        check(
            "events",
            events == case.events,
            format!("{:?}", case.events),
            format!("{events:?}"),
        );
        let show = |list: &[[i64; 4]]| {
            format!(
                "{:?}",
                list.iter()
                    .map(|&[ty, x, y, z]| (
                        ty,
                        f64::from_bits(x as u64),
                        f64::from_bits(y as u64),
                        f64::from_bits(z as u64),
                    ))
                    .collect::<Vec<_>>()
            )
        };
        check(
            "spawned",
            spawned == case.spawned,
            show(&case.spawned),
            show(&spawned),
        );
        check(
            "ownerHealth",
            owner_health == case.owner_health,
            f32::from_bits(case.owner_health as u32).to_string(),
            f32::from_bits(owner_health as u32).to_string(),
        );
        check(
            "targetRandom",
            target_random == case.target_random,
            case.target_random.to_string(),
            target_random.to_string(),
        );
        check(
            "projectileRandom",
            projectile_random == case.projectile_random,
            case.projectile_random.to_string(),
            projectile_random.to_string(),
        );
    }
}

/// 载具一刻的状态行。 / One tick of vehicle state.
fn vehicle_frame(
    tick: i64,
    entity: &mc_bamboo_blocks::entity::Entity,
    damage: f32,
    hurt_time: i32,
    hurt_dir: i32,
    fuse: i32,
) -> String {
    format!(
        "{tick}:{}:{hurt_time}:{hurt_dir}:{}:{fuse}:{},{},{}",
        damage.to_bits() as i32,
        entity.remaining_fire_ticks,
        entity.delta.x.to_bits() as i64,
        entity.delta.y.to_bits() as i64,
        entity.delta.z.to_bits() as i64,
    )
}
