//! 烟花、喷溅 / 滞留药水飞向依附实体（画、展示框、拴绳结、坐垫）和船的对拍。官方侧场景见
//! `MobOracle.playProjectileAttached`；两侧都只滤掉 `projectile_shoot`。
//!
//! Oracle replays for fireworks and splash / lingering potions flying at block-attached
//! entities (painting, item frame, leash knot, cushion) and a boat. The reference scene is
//! `MobOracle.playProjectileAttached`; both sides drop only `projectile_shoot`.

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ProjectileAttachedCase {
    name: String,
    target_alive: bool,
    projectile_alive: bool,
    spawned: Vec<[i64; 4]>,
    sounds: Vec<i32>,
    level_events: Vec<[i32; 5]>,
    events: Vec<String>,
    event_pos: Vec<[i64; 3]>,
}

/// 带基础药水的一瓶药。
///
/// One bottle with a base potion.
fn potion_stack(item: i32, potion: i32) -> mc_bamboo_protocol::item::ItemStack {
    use mc_bamboo_data::registries::data_component_type as kinds;
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry},
        item::ItemStack,
    };
    let mut patch = ComponentPatch::new();
    patch.put(
        kinds::POTION_CONTENTS,
        PatchEntry::Set(ComponentValue::PotionContents {
            potion: Some(potion),
            custom_color: None,
            custom_effects: Vec::new(),
            custom_name: None,
        }),
    );
    let mut stack = ItemStack::new(item, 1);
    let (added, removed) = patch.to_opaque();
    stack.added = added;
    stack.removed = removed;
    stack
}

impl Report {
    /// 烟花、喷溅 / 滞留药水命中依附实体和船的对拍。
    ///
    /// Replay fireworks and splash / lingering potions hitting attached entities and a boat.
    pub(super) fn replay_projectile_attached(&mut self, case: &ProjectileAttachedCase) {
        use mc_bamboo_blocks::{
            BlockState, BlockTicks, Effect, World,
            entity::{
                Entity, EntityKind, firework_rocket::FireworkShot, splash_potion::SplashShot,
            },
        };
        use mc_bamboo_core::{BlockPos, Direction, Vec3};
        use mc_bamboo_data::{blocks, items, registries::entity_type as ids};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let name = case.name.as_str();
        let is_knot = name.ends_with("_knot");
        let is_frame = name.ends_with("_frame");
        let is_cushion = name.ends_with("_cushion");
        let is_boat = name.ends_with("_boat");
        let anchor = BlockPos::new(4, 64, 0);
        // 慢速靠近船的烟花：只考命中检测，烟花自己的箱子碰不到船（实体移动撞船还没建模）。
        // A slow firework creeping at the boat: only hit detection is tested, its own box never
        // touches the boat (entity movement against boats is not modelled yet).
        let slow_firework = name == "projectile_attached_firework_boat";
        let mut level = MobLevel {
            raid: None,
            blocks: Default::default(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: 2,
                clock: 1000,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(1),
            players: Vec::new(),
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
        };
        for x in 0..=10 {
            for z in -7..=6 {
                level
                    .blocks
                    .insert(BlockPos::new(x, 63, z), BlockState(blocks::OBSIDIAN));
            }
        }
        if is_knot {
            level.blocks.insert(anchor, BlockState(blocks::OAK_FENCE));
        } else if !is_cushion && !is_boat {
            level.blocks.insert(anchor, BlockState(blocks::OBSIDIAN));
        }
        level.game_event_listeners.observed = Some(Vec::new());
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let (target_uid, proj_uid) = {
            let mut world = World::new(&mut level, &mut ticks);
            let target = if is_knot {
                Entity::leash_knot(anchor)
            } else if is_frame {
                let mut frame =
                    Entity::item_frame(BlockPos::new(4, 64, 1), Direction::South, false);
                if let EntityKind::ItemFrame(f) = &mut frame.kind {
                    f.item = ItemStack::new(items::DIAMOND, 1);
                }
                frame
            } else if is_cushion {
                Entity::cushion(Vec3::new(4.5, 64.0, 1.5), 0)
            } else if is_boat {
                Entity::boat(ids::OAK_BOAT, Vec3::new(4.5, 64.0, 1.5))
            } else {
                Entity::painting(
                    BlockPos::new(4, 64, 1),
                    Direction::South,
                    mc_bamboo_data::painting::DEFAULT_VARIANT,
                )
            };
            let target_uid = world.spawn_entity(target);

            // 拴绳结的箱子从 y=64.375 起，药水从 64.7 扔才落在结上。
            // The knot's box starts at y=64.375; potions start at 64.7 to land on the knot.
            let py = if is_cushion || is_boat {
                64.2
            } else if is_knot {
                64.7
            } else {
                64.5
            };
            let position = Vec3::new(4.5, py, if slow_firework { 2.9 } else { 2.5 });
            let proj_uid = if name.starts_with("projectile_attached_firework_") {
                world.spawn_firework(&FireworkShot {
                    position,
                    owner: None,
                    owner_uuid: None,
                    item: ItemStack::new(items::FIREWORK_ROCKET, 1),
                    shot_at_angle: true,
                    attached_to_target: None,
                    shoot: None,
                })
            } else {
                let item = if name.starts_with("projectile_attached_lingering_") {
                    items::LINGERING_POTION
                } else {
                    items::SPLASH_POTION
                };
                world.spawn_entity(Entity::thrown_splash_potion(&SplashShot {
                    position,
                    direction: Vec3::new(0.0, 0.0, -1.0),
                    power: 0.0,
                    uncertainty: 0.0,
                    source_movement: None,
                    owner: None,
                    owner_uuid: None,
                    item: potion_stack(item, mc_bamboo_data::registries::potion::REGENERATION),
                }))
            };
            world.with_entity_mut(proj_uid, &mut |entity| {
                entity.delta = Vec3::new(0.0, 0.0, if slow_firework { -0.05 } else { -0.8 });
            });
            (target_uid, proj_uid)
        };

        let mut sounds = Vec::new();
        let mut level_events = Vec::new();
        for step in 1..=if slow_firework { 10 } else { 6 } {
            ticks.set_time(1000 + i64::from(step));
            let mut world = World::new(&mut level, &mut ticks);
            world.tick_entities();
            for eff in world.drain_effects() {
                match eff {
                    Effect::Sound { sound, .. } => sounds.push(sound),
                    Effect::LevelEvent {
                        event, pos, data, ..
                    } => level_events.push([event, pos.x, pos.y, pos.z, data]),
                    _ => {}
                }
            }
        }

        let ours_target_alive = level.entities.get(target_uid).is_some_and(|e| !e.removed);
        let ours_projectile_alive = level.entities.get(proj_uid).is_some_and(|e| !e.removed);
        let ours_spawned: Vec<[i64; 4]> = level
            .entities
            .iter()
            .filter(|e| e.id != target_uid && e.id != proj_uid)
            .map(|e| {
                [
                    i64::from(e.kind.entity_type()),
                    e.position.x.to_bits() as i64,
                    e.position.y.to_bits() as i64,
                    e.position.z.to_bits() as i64,
                ]
            })
            .collect();
        let (ours_events, ours_event_pos): (Vec<String>, Vec<[i64; 3]>) = level
            .game_event_listeners
            .observed
            .take()
            .unwrap_or_default()
            .into_iter()
            .filter(|(ev, _, _)| *ev != mc_bamboo_blocks::game_event::GameEvent::ProjectileShoot)
            .map(|(ev, pos, _)| {
                (
                    format!("minecraft:{}", ev.name()),
                    [
                        pos.x.to_bits() as i64,
                        pos.y.to_bits() as i64,
                        pos.z.to_bits() as i64,
                    ],
                )
            })
            .unzip();

        if ours_target_alive != case.target_alive {
            self.mismatch(format!(
                "{name} targetAlive: official {}, bamboo {ours_target_alive}",
                case.target_alive
            ));
        }
        self.steps += 1;
        if ours_projectile_alive != case.projectile_alive {
            self.mismatch(format!(
                "{name} projectileAlive: official {}, bamboo {ours_projectile_alive}",
                case.projectile_alive
            ));
        }
        self.steps += 1;
        if ours_spawned != case.spawned {
            let show = |list: &[[i64; 4]]| {
                list.iter()
                    .map(|&[ty, x, y, z]| {
                        (
                            ty,
                            f64::from_bits(x as u64),
                            f64::from_bits(y as u64),
                            f64::from_bits(z as u64),
                        )
                    })
                    .collect::<Vec<_>>()
            };
            self.mismatch(format!(
                "{name} spawned: official {:?}, bamboo {:?}",
                show(&case.spawned),
                show(&ours_spawned)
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
        if level_events != case.level_events {
            self.mismatch(format!(
                "{name} levelEvents: official {:?}, bamboo {level_events:?}",
                case.level_events
            ));
        }
        self.steps += 1;
        if ours_events != case.events {
            self.mismatch(format!(
                "{name} events: official {:?}, bamboo {ours_events:?}",
                case.events
            ));
        }
        self.steps += 1;
        if ours_event_pos != case.event_pos {
            let show = |list: &[[i64; 3]]| {
                list.iter()
                    .map(|bits| bits.map(|b| f64::from_bits(b as u64)))
                    .collect::<Vec<_>>()
            };
            self.mismatch(format!(
                "{name} eventPos: official {:?}, bamboo {:?}",
                show(&case.event_pos),
                show(&ours_event_pos)
            ));
        }
        self.steps += 1;
    }
}
