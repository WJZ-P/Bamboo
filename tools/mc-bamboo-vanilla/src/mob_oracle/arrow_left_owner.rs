//! 箭「离开主人」的对拍：`Projectile.isOutsideOwnerCollisionRange` 看主人的根载具连同它身上
//! 全部乘客。猪坐在船上射箭，箭的范围碰到船、碰不到猪；对照题猪不坐船。官方侧场景见
//! `MobOracle.playArrowLeftOwner`；只 tick 箭，比每刻的 `leftOwner` 和位置。
//!
//! Oracle replays for an arrow leaving its owner: `Projectile.isOutsideOwnerCollisionRange`
//! checks the owner's root vehicle and every passenger on it. A pig in a boat owns the arrow,
//! whose range touches the boat but not the pig; the control case has no boat. The reference
//! scene is `MobOracle.playArrowLeftOwner`; only the arrow ticks, and `leftOwner` and the
//! position are compared per tick.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ArrowLeftOwnerCase {
    name: String,
    riding: bool,
    /// `刻:leftOwner@x,y,z`。 / `tick:leftOwner@x,y,z`.
    frames: Vec<String>,
}

impl Report {
    /// 船（可选）、坐在上面的猪和猪射出的一支慢箭；只 tick 箭 6 刻。
    ///
    /// An optional boat, a pig sitting in it and a slow arrow the pig owns; only the
    /// arrow ticks, for 6 ticks.
    pub(super) fn replay_arrow_left_owner(&mut self, case: &ArrowLeftOwnerCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{Entity, EntityKind, JavaRandom, mob::MobType},
        };
        use mc_bamboo_data::registries::entity_type as ids;

        self.cases += 1;
        let name = case.name.as_str();
        let boat = name.ends_with("_boat");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        for x in -4..=6 {
            for z in -4..=4 {
                level.blocks.insert(
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let (pig, arrow) = {
            let mut world = World::new(&mut level, &mut ticks);
            let vehicle = boat.then(|| {
                world.spawn_entity(Entity::boat(ids::OAK_BOAT, Vec3::new(0.5, 64.0, 0.5)))
            });
            let pig =
                world.spawn_entity(Entity::by_mob_type(MobType::Pig, Vec3::new(0.5, 64.0, 0.5)));
            world.with_entity_mut(pig, &mut |e| {
                if let Some(state) = e.kind.mob_mut() {
                    state.no_ai = true;
                }
            });
            if let Some(vehicle) = vehicle {
                world.start_riding(pig, vehicle);
            }
            world.with_entity_mut(pig, &mut |e| e.position = Vec3::new(0.5, 64.2, 0.5));
            let pig_uuid = world.entity(pig).map(|e| e.uuid);
            let mut entity = Entity::arrow(Vec3::new(2.3, 65.0, 0.5));
            entity.delta = Vec3::new(0.05, 0.2, 0.0);
            if let EntityKind::Arrow(data) = &mut entity.kind {
                data.owner = Some(pig);
                data.owner_uuid = pig_uuid;
            }
            let arrow = world.spawn_entity(entity);
            world.with_entity_mut(arrow, &mut |e| {
                e.random = JavaRandom::new(11);
                e.y_rot = 0.0;
                if let EntityKind::Arrow(data) = &mut e.kind {
                    data.pitch = 0.0;
                }
            });
            let _ = world.drain_effects();
            (pig, arrow)
        };
        let mut frames = Vec::new();
        for tick in 1..=6 {
            ticks.set_time(1000 + tick);
            let mut world = World::new(&mut level, &mut ticks);
            let kept = world.tick_one_entity_kept(arrow);
            let _ = world.drain_effects();
            let Some(kept) = kept else {
                break;
            };
            let left = matches!(&kept.kind, EntityKind::Arrow(data) if data.left_owner);
            frames.push(format!(
                "{tick}:{left}@{},{},{}",
                egg::SpawnEggDataCase::java_double(kept.position.x),
                egg::SpawnEggDataCase::java_double(kept.position.y),
                egg::SpawnEggDataCase::java_double(kept.position.z),
            ));
        }
        let riding = level.entities.get(pig).is_some_and(|e| e.vehicle.is_some());
        self.steps += 1;
        if riding != case.riding {
            self.mismatch(format!(
                "{name} riding: official {}, bamboo {riding}",
                case.riding
            ));
        }
        self.steps += 1;
        if frames != case.frames {
            self.mismatch(format!(
                "{name} frames: official {:?}, bamboo {frames:?}",
                case.frames
            ));
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectileLeftOwnerCase {
    name: String,
    riding: bool,
    /// `刻:leftOwner:还在@x,y,z`。 / `tick:leftOwner:present@x,y,z`.
    frames: Vec<String>,
    events: Vec<String>,
}

impl Report {
    /// 其余投射物离开主人：船上的猪当主人，只 tick 投射物 6 刻。`_rider` 题船上再坐一只猪，
    /// 雪球从上往下穿过两只猪。官方侧场景见 `MobOracle.playProjectileLeftOwner`。
    ///
    /// The remaining projectiles leaving their owner: a pig in a boat owns the projectile and
    /// only the projectile ticks, for 6 ticks. In the `_rider` case a second pig shares the boat
    /// and a snowball falls through both pigs. The reference scene is
    /// `MobOracle.playProjectileLeftOwner`.
    pub(super) fn replay_projectile_left_owner(&mut self, case: &ProjectileLeftOwnerCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{
                Entity, EntityKind, JavaRandom,
                dragon_fireball::DragonFireballShot,
                firework_rocket::FireworkShot,
                mob::MobType,
                small_fireball::FireballShot,
                splash_potion::SplashShot,
                thrown_egg::{EggShot, ThrowableKind},
                wind_charge::{WindChargeShot, WindChargeVariant},
            },
        };
        use mc_bamboo_data::{items, registries::entity_type as ids};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let rider = name.ends_with("_rider");
        let wind = name.ends_with("_wind_charge_boat");
        let breeze = name.ends_with("_breeze_charge_rider");
        let dragon = name.ends_with("_dragon_fireball_rider");
        let player_id = 1025;
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        for x in -4..=6 {
            for z in -4..=4 {
                level.blocks.insert(
                    BlockPos::new(x, 63, z),
                    BlockState(mc_bamboo_data::blocks::STONE),
                );
            }
        }
        if wind {
            level
                .players
                .push(super::attached_followups::oracle_player_view(
                    player_id,
                    Vec3::new(0.5, 65.0, 0.5),
                    false,
                ));
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let (owner, proj, boat) = {
            let mut world = World::new(&mut level, &mut ticks);
            let boat = world.spawn_entity(Entity::boat(ids::OAK_BOAT, Vec3::new(0.5, 64.0, 0.5)));
            let mut seat = |mob_type, z| {
                let pig =
                    world.spawn_entity(Entity::by_mob_type(mob_type, Vec3::new(0.5, 64.0, 0.5)));
                world.with_entity_mut(pig, &mut |e| {
                    if let Some(state) = e.kind.mob_mut() {
                        state.no_ai = true;
                    }
                });
                // 官方侧 `startRiding(boat, force=true, …)`；船坐得下两名乘客。
                // The reference side forces `startRiding`; a boat seats two.
                world.start_riding_with_limit(pig, boat, 2);
                world.with_entity_mut(pig, &mut |e| e.position = Vec3::new(0.5, 64.2, z));
                pig
            };
            let owner_id = if wind {
                world.with_entity_mut(boat, &mut |entity| entity.passengers.push(player_id));
                player_id
            } else {
                let kind = if breeze {
                    MobType::Breeze
                } else {
                    MobType::Pig
                };
                let z = if breeze || dragon { 1.25 } else { 0.5 };
                let owner = seat(kind, z);
                if rider {
                    seat(MobType::Pig, 0.5);
                }
                owner
            };
            let owner = Some(owner_id);
            let owner_uuid = world
                .entity(owner_id)
                .map(|e| e.uuid)
                .or_else(|| world.level().player_view(owner_id).and_then(|p| p.uuid));
            let position = if wind {
                Vec3::new(-1.5, 64.2, 0.5)
            } else if rider {
                Vec3::new(0.5, 66.0, 0.5)
            } else {
                Vec3::new(2.25, 64.6, 0.5)
            };
            let delta = if wind {
                Vec3::new(0.8, 0.0, 0.0)
            } else if rider {
                Vec3::new(0.0, if breeze || dragon { -0.55 } else { -0.5 }, 0.0)
            } else {
                Vec3::new(0.02, 0.2, 0.0)
            };
            let proj = match name.trim_start_matches("projectile_left_owner_") {
                "snowball" | "snowball_rider" => world.spawn_entity(Entity::thrown_egg(&EggShot {
                    position,
                    direction: Vec3::default(),
                    power: 0.0,
                    uncertainty: 0.0,
                    projectile: ThrowableKind::Snowball,
                    source_movement: None,
                    owner,
                    owner_uuid,
                    item: ItemStack::new(items::SNOWBALL, 1),
                })),
                "potion" => world.spawn_entity(Entity::thrown_splash_potion(&SplashShot {
                    position,
                    direction: Vec3::default(),
                    power: 0.0,
                    uncertainty: 0.0,
                    source_movement: None,
                    owner,
                    owner_uuid,
                    item: ItemStack::new(items::SPLASH_POTION, 1),
                })),
                "spit" => {
                    let mut spit = Entity::new(EntityKind::LlamaSpit(Box::default()), position);
                    if let EntityKind::LlamaSpit(data) = &mut spit.kind {
                        data.owner = owner;
                        data.owner_uuid = owner_uuid;
                    }
                    world.spawn_entity(spit)
                }
                "fireball" => world.spawn_small_fireball(&FireballShot {
                    position,
                    direction: Vec3::new(0.0, 1.0, 0.0),
                    shoot: None,
                    owner,
                    owner_uuid,
                    item: ItemStack::empty(),
                    rotation: None,
                }),
                "firework" => world.spawn_firework(&FireworkShot {
                    position,
                    owner,
                    owner_uuid,
                    item: ItemStack::new(items::FIREWORK_ROCKET, 1),
                    shot_at_angle: true,
                    attached_to_target: None,
                    shoot: None,
                }),
                "bullet" => {
                    let mut bullet =
                        Entity::new(EntityKind::ShulkerBullet(Box::default()), position);
                    if let EntityKind::ShulkerBullet(data) = &mut bullet.kind {
                        data.owner = owner;
                        data.owner_uuid = owner_uuid;
                    }
                    world.spawn_entity(bullet)
                }
                "wind_charge_boat" | "breeze_charge_rider" => {
                    let variant = if wind {
                        WindChargeVariant::Player
                    } else {
                        WindChargeVariant::Breeze
                    };
                    world.spawn_entity(Entity::wind_charge(&WindChargeShot {
                        position,
                        direction: delta,
                        power: 0.0,
                        uncertainty: 0.0,
                        variant,
                        owner,
                        owner_uuid,
                    }))
                }
                "dragon_fireball_rider" => {
                    world.spawn_entity(Entity::dragon_fireball(&DragonFireballShot {
                        position,
                        direction: delta,
                        owner,
                        owner_uuid,
                    }))
                }
                _ => {
                    self.mismatch(format!("{name}: unknown case"));
                    return;
                }
            };
            world.with_entity_mut(proj, &mut |e| {
                e.delta = delta;
                e.random = JavaRandom::new(11);
            });
            let _ = world.drain_effects();
            (owner_id, proj, boat)
        };
        if wind {
            level.players[0].combat.vehicle = Some(boat);
        }
        if wind || breeze || dragon {
            level.game_event_listeners.observed = Some(Vec::new());
        }
        let mut frames = Vec::new();
        let mut events = Vec::new();
        let mut last: Option<Entity> = None;
        for tick in 1..=6 {
            ticks.set_time(1000 + tick);
            let mut world = World::new(&mut level, &mut ticks);
            if let Some(kept) = world.tick_one_entity_kept(proj) {
                last = Some(kept);
            }
            let _ = world.drain_effects();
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
            let Some(kept) = &last else {
                break;
            };
            let left = match &kept.kind {
                EntityKind::Egg(data) => data.left_owner,
                EntityKind::SplashPotion(data) => data.left_owner,
                EntityKind::LlamaSpit(data) => data.left_owner,
                EntityKind::SmallFireball(data) => data.left_owner,
                EntityKind::FireworkRocket(data) => data.left_owner,
                EntityKind::ShulkerBullet(data) => data.left_owner,
                EntityKind::WindCharge(data) => data.left_owner,
                EntityKind::DragonFireball(data) => data.left_owner,
                _ => false,
            };
            frames.push(format!(
                "{tick}:{left}:{}@{},{},{}",
                !kept.removed,
                egg::SpawnEggDataCase::java_double(kept.position.x),
                egg::SpawnEggDataCase::java_double(kept.position.y),
                egg::SpawnEggDataCase::java_double(kept.position.z),
            ));
        }
        let riding = if wind {
            level.players[0].combat.vehicle.is_some()
        } else {
            level
                .entities
                .get(owner)
                .is_some_and(|e| e.vehicle.is_some())
        };
        self.steps += 1;
        if riding != case.riding {
            self.mismatch(format!(
                "{name} riding: official {}, bamboo {riding}",
                case.riding
            ));
        }
        self.steps += 1;
        if wind || breeze || dragon {
            self.steps += 1;
            if events != case.events {
                self.mismatch(format!(
                    "{name} events: official {:?}, bamboo {events:?}",
                    case.events
                ));
            }
        }
        if frames != case.frames {
            self.mismatch(format!(
                "{name} frames: official {:?}, bamboo {frames:?}",
                case.frames
            ));
        }
    }
}
