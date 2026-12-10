//! 其余投射物首刻的 `PROJECTILE_SHOOT`：风弹（玩家 / 旋风人）、羊驼唾沫、小火球、大火球、
//! 凋灵之首、龙息火球、烟花、钓鱼浮漂。官方侧场景见 `MobOracle.playProjectileShoot`；两侧都
//! 不滤事件。
//!
//! Oracle replays for the first-tick `PROJECTILE_SHOOT` of the remaining projectiles: player
//! and breeze wind charges, llama spit, small and large fireballs, a wither skull, a dragon
//! fireball, fireworks and a fishing hook. The reference scene is
//! `MobOracle.playProjectileShoot`; neither side filters events.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectileShootCase {
    name: String,
    alive: bool,
    /// `刻:事件:来源@x,y,z`，来源是 `owner` / `self` / `none` / `other`。
    /// `tick:event:source@x,y,z`, the source being `owner`, `self`, `none` or `other`.
    events: Vec<String>,
}

impl Report {
    /// 投射物带着主人在空中飞几刻，或者首刻就撞墙。
    ///
    /// A projectile with its owner flies for a few ticks, or hits a wall on its first tick.
    pub(super) fn replay_projectile_shoot(&mut self, case: &ProjectileShootCase) {
        use mc_bamboo_blocks::{
            BlockTicks, World,
            entity::{
                Entity, EntityKind,
                dragon_fireball::DragonFireballShot,
                firework_rocket::FireworkShot,
                fishing_hook::FishingHookCast,
                large_fireball::DEFAULT_EXPLOSION_POWER,
                mob::MobType,
                small_fireball::FireballShot,
                wind_charge::{WindChargeShot, WindChargeVariant},
                wither_skull::WitherSkullShot,
            },
        };
        use mc_bamboo_data::{blocks, items};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let wall = name.ends_with("_wall");
        let owner_removed = name.ends_with("_owner_removed");
        // `AbstractWindCharge.tick`：高出 `getMaxY() + 30` 时原地爆炸再丢弃。
        // `AbstractWindCharge.tick`: above `getMaxY() + 30` it explodes in place and discards.
        let high = name.ends_with("_high");
        let mut level = super::arrow_deflect::projectile_level(1 << 24);
        for x in -4..=14 {
            for z in -4..=4 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::OBSIDIAN));
            }
        }
        if wall || owner_removed {
            for y in 64..=67 {
                for z in -3..=3 {
                    level
                        .blocks
                        .insert(BlockPos::new(5, y, z), BlockState(blocks::OBSIDIAN));
                }
            }
        }
        let player_owned = matches!(
            name,
            "projectile_shoot_wind_charge"
                | "projectile_shoot_wind_charge_wall"
                | "projectile_shoot_wind_charge_high"
                | "projectile_shoot_firework"
                | "projectile_shoot_fishing_hook"
        );
        let player_id = 1025;
        let owner_pos = Vec3::new(0.5, 64.0, 3.5);
        if player_owned {
            let mut view =
                super::attached_followups::oracle_player_view(player_id, owner_pos, false);
            if name == "projectile_shoot_fishing_hook" {
                view.main_hand = items::FISHING_ROD;
            }
            level.players.push(view);
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let start = if wall {
            Vec3::new(4.3, 65.5, 0.5)
        } else if owner_removed {
            Vec3::new(2.5, 65.5, 0.5)
        } else if high {
            Vec3::new(2.5, 350.5, -1.5)
        } else {
            Vec3::new(2.5, 66.0, -1.5)
        };
        let forward = Vec3::new(1.0, 0.0, 0.0);
        let (owner, proj) = {
            let mut world = World::new(&mut level, &mut ticks);
            let owner = if player_owned {
                Some(player_id)
            } else if name == "projectile_shoot_firework_no_owner" {
                None
            } else {
                let mob = if name.contains("wither_skull") {
                    MobType::Wither
                } else if name.contains("breeze") {
                    MobType::Breeze
                } else if name.contains("llama") {
                    MobType::Llama
                } else if owner_removed {
                    MobType::EnderDragon
                } else {
                    MobType::Blaze
                };
                let uid = world.spawn_entity(Entity::by_mob_type(mob, owner_pos));
                world.with_entity_mut(uid, &mut |e| {
                    if let Some(state) = e.kind.mob_mut() {
                        state.no_ai = true;
                        if mob == MobType::Wither {
                            state.health = 100.0;
                        }
                    }
                });
                Some(uid)
            };
            let owner_uuid = owner.and_then(|uid| {
                world
                    .entity(uid)
                    .map(|e| e.uuid)
                    .or_else(|| world.level().player_view(uid).and_then(|p| p.uuid))
            });
            let fireball = FireballShot {
                position: start,
                direction: forward,
                shoot: None,
                owner,
                owner_uuid,
                item: ItemStack::empty(),
                rotation: None,
            };
            let wind_charge = |variant| WindChargeShot {
                position: start,
                direction: forward,
                power: 1.0,
                uncertainty: 0.0,
                variant,
                owner,
                owner_uuid,
            };
            let firework = FireworkShot {
                position: start,
                owner,
                owner_uuid,
                item: ItemStack::new(items::FIREWORK_ROCKET, 1),
                shot_at_angle: true,
                attached_to_target: None,
                shoot: None,
            };
            let proj = match name {
                "projectile_shoot_small_fireball" | "projectile_shoot_small_fireball_wall" => {
                    world.spawn_small_fireball(&fireball)
                }
                "projectile_shoot_large_fireball" => {
                    world.spawn_large_fireball(&fireball, DEFAULT_EXPLOSION_POWER)
                }
                "projectile_shoot_wither_skull" | "projectile_shoot_wither_skull_high" => world
                    .spawn_wither_skull_shot(&WitherSkullShot {
                        position: start,
                        direction: forward,
                        dangerous: false,
                        owner,
                        owner_uuid,
                        owner_y_rot: 0.0,
                        owner_x_rot: 0.0,
                    }),
                "projectile_shoot_dragon_fireball"
                | "projectile_shoot_dragon_fireball_owner_removed" => world
                    .spawn_dragon_fireball_shot(&DragonFireballShot {
                        position: start,
                        direction: forward,
                        owner,
                        owner_uuid,
                    }),
                "projectile_shoot_wind_charge"
                | "projectile_shoot_wind_charge_wall"
                | "projectile_shoot_wind_charge_high" => {
                    world.spawn_wind_charge_shot(&wind_charge(WindChargeVariant::Player))
                }
                "projectile_shoot_breeze_wind_charge"
                | "projectile_shoot_breeze_wind_charge_high" => {
                    world.spawn_wind_charge_shot(&wind_charge(WindChargeVariant::Breeze))
                }
                "projectile_shoot_llama_spit" => {
                    let mut spit = Entity::new(EntityKind::LlamaSpit(Box::default()), start);
                    if let EntityKind::LlamaSpit(data) = &mut spit.kind {
                        data.owner = owner;
                        data.owner_uuid = owner_uuid;
                    }
                    world.spawn_entity(spit)
                }
                "projectile_shoot_firework" | "projectile_shoot_firework_no_owner" => {
                    world.spawn_firework(&firework)
                }
                "projectile_shoot_fishing_hook" => {
                    world.spawn_fishing_hook_cast(&FishingHookCast {
                        owner: player_id,
                        owner_uuid: owner_uuid.unwrap_or_default(),
                        owner_position: owner_pos,
                        owner_eye_y: owner_pos.y + f64::from(1.62_f32),
                        owner_yaw: 0.0,
                        owner_pitch: 0.0,
                        luck: 0,
                        lure_speed: 0,
                    })
                }
                _ => {
                    self.mismatch(format!("{name}: unknown case"));
                    return;
                }
            };
            // 浮漂留在按主人算的位置；速度两侧都直接给定。
            // The hook stays where its owner put it; both sides set the velocity outright.
            let delta = if name == "projectile_shoot_fishing_hook" {
                Vec3::new(0.4, 0.1, 0.0)
            } else if wall {
                Vec3::new(1.0, 0.0, 0.0)
            } else {
                Vec3::new(0.4, 0.0, 0.0)
            };
            world.with_entity_mut(proj, &mut |e| e.delta = delta);
            (owner, proj)
        };

        level.game_event_listeners.observed = Some(Vec::new());
        let mut events = Vec::new();
        for tick in 1..=6 {
            ticks.set_time(1000 + tick);
            {
                let mut world = World::new(&mut level, &mut ticks);
                if owner_removed {
                    if tick == 2
                        && let Some(owner) = owner
                    {
                        world.with_entity_mut(owner, &mut |entity| entity.discard());
                    }
                    let _ = world.tick_one_entity_kept(proj);
                } else {
                    world.tick_entities();
                }
                let _ = world.drain_effects();
            }
            for (event, at, context) in level
                .game_event_listeners
                .observed
                .as_mut()
                .map(std::mem::take)
                .unwrap_or_default()
            {
                let source = match context.source_entity {
                    None => "none",
                    Some(uid) if Some(uid) == owner => "owner",
                    Some(uid) if uid == proj => "self",
                    Some(_) => "other",
                };
                events.push(format!(
                    "{tick}:{}:{source}@{},{},{}",
                    event.full_name(),
                    egg::SpawnEggDataCase::java_double(at.x),
                    egg::SpawnEggDataCase::java_double(at.y),
                    egg::SpawnEggDataCase::java_double(at.z),
                ));
            }
        }
        if owner_removed {
            self.steps += 1;
            let clouds: Vec<_> = level
                .entities
                .iter()
                .filter_map(|entity| match entity.kind {
                    EntityKind::AreaEffectCloud(cloud) => Some((cloud.owner, cloud.owner_uuid)),
                    _ => None,
                })
                .collect();
            if clouds != [(None, None)] {
                self.mismatch(format!(
                    "{name} expected one unowned breath cloud, bamboo {clouds:?}"
                ));
            }
        }
        let alive = level.entities.get(proj).is_some_and(|e| !e.removed);
        self.steps += 1;
        if events != case.events {
            self.mismatch(format!(
                "{name} events: official {:?}, bamboo {events:?}",
                case.events
            ));
        }
        self.steps += 1;
        if alive != case.alive {
            self.mismatch(format!(
                "{name} alive: official {}, bamboo {alive}",
                case.alive
            ));
        }
    }
}
