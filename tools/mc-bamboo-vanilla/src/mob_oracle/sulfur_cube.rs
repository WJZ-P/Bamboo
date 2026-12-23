//! 硫磺方块怪的逐刻对拍和存档往返。
//!
//! Sulfur-cube per-tick comparison and save round trip.

use mc_bamboo_blocks::entity::KindPublic;
use mc_bamboo_blocks::entity::mob::{MobType, interact::MobInteractRequest, sulfur_cube};
use mc_bamboo_core::Hand;
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_protocol::packet::play::EquipmentSlot;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SulfurCubeCase {
    name: String,
    first_id: i32,
    /// 立方体随机源的种子（`sulfur_cube_grow_water` 换过种子才溅水）。
    ///
    /// The cube's random seed (`sulfur_cube_grow_water` tries seeds until it splashes).
    seed: i64,
    blocks: Vec<[i32; 4]>,
    frames: Vec<SulfurFrame>,
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct SulfurFrame {
    gone: bool,
    tempted: Option<bool>,
    #[serde(flatten)]
    state: Option<SulfurState>,
    level_seed: i64,
    spawned: i32,
    /// `sulfur_cube_interact` / `_grow*`：这一刻的游戏事件（`名字@x,y,z|来源|状态`）。
    ///
    /// `sulfur_cube_interact` / `_grow*`: this tick's game events (`name@x,y,z|source|state`).
    #[serde(default)]
    events: Option<Vec<String>>,
    /// `sulfur_cube_grow*`：这一刻的全部声音，写法同 `honey`。
    ///
    /// `sulfur_cube_grow*`: every sound of this tick, written as in `honey`.
    #[serde(default)]
    sounds: Option<Vec<[i64; 7]>>,
    /// `sulfur_cube_interact`：这一刻新掉落物的 `[物品, 数量, x, y, z 原始位]`。
    ///
    /// `sulfur_cube_interact`: this tick's new drops as `[item, count, x, y, z bits]`.
    #[serde(default)]
    drops: Option<Vec<[i64; 5]>>,
    /// `sulfur_cube_interact`：BODY 掉落几率的 float 原始位。
    ///
    /// `sulfur_cube_interact`: the raw float bits of the BODY drop chance.
    #[serde(default)]
    body_chance: Option<i32>,
    /// `sulfur_cube_split*`：这一刻分裂出来的 `[x, y, z, 朝向的原始位, 大小, 血量的原始位, 年龄]`。
    ///
    /// `sulfur_cube_split*`: this tick's children as `[x, y, z, yaw bits, size, health bits, age]`.
    #[serde(default)]
    splits: Option<Vec<[i64; 7]>>,
}

/// `sulfur_cube_interact` 的交互日程：第几刻、玩家手里拿什么。
///
/// The `sulfur_cube_interact` schedule: which tick and what the player holds.
fn interact_held(tick: usize) -> Option<ItemStack> {
    use mc_bamboo_data::items;
    match tick {
        3 | 5 => Some(ItemStack::new(items::COAL_BLOCK, 2)),
        7 => Some(ItemStack::new(items::SHEARS, 1)),
        9 => Some(ItemStack::new(items::WHITE_WOOL, 1)),
        _ => None,
    }
}

/// Java 夹具里的玩家：`FIRST_ID + 1024`，站在 (2.5, 61, 0.5)。
///
/// The Java fixture's player: `FIRST_ID + 1024`, standing at (2.5, 61, 0.5).
fn interact_request(first_id: i32, held: ItemStack) -> MobInteractRequest {
    MobInteractRequest {
        player_uid: first_id + 1024,
        player_uuid: ((1_u128 << 64) | 3).to_be_bytes(),
        hand: Hand::Main,
        held,
        other_item: mc_bamboo_data::items::AIR,
        creative: false,
        position: Vec3::new(2.5, 61.0, 0.5),
        player_height: 1.8,
        sneaking: false,
        difficulty: 2,
        hit_pos: None,
        spectator: false,
    }
}

#[derive(Debug, Deserialize, PartialEq)]
struct SulfurState {
    motion: [i64; 8],
    seed: i64,
    /// 血量、hurtTime、deathTime、noActionTime、大小、fuse、着地、BODY 物品 ID。
    state: [i32; 8],
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SulfurCubeSaveCase {
    item: i32,
    fuse: i32,
    nbt: String,
    reloaded: String,
}

/// 存档里要逐键比的字段：官方 `saveWithoutId` 的公共键加上硫磺方块怪自己的三项。
const SAVE_KEYS: &[&str] = &[
    "Size",
    "wasOnGround",
    "pickup_timer",
    "from_bucket",
    "fuse",
    "Health",
    "Pos",
    "Rotation",
    "Invulnerable",
    "Motion",
    "PersistenceRequired",
    "equipment",
];

impl SulfurCubeCase {
    fn level(&self) -> MobLevel {
        MobLevel {
            raid: None,
            blocks: self
                .blocks
                .iter()
                .map(|&[x, y, z, state]| (BlockPos::new(x, y, z), BlockState(state as u32)))
                .collect(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                difficulty: 2,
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
            poi: mc_bamboo_world::poi::PoiStore::new(),
            // 立方体自己占 `first_id`，爆炸掉落从下一个开始。
            // The cube holds `first_id`; blast drops start from the next one.
            entities: Entities::with_next_id(self.first_id + 1),
            players: Vec::new(),
            game: None,
            inhabited: Default::default(),
            mob_teams: Default::default(),
            ignore_bed_monsters: false,
            short_hunger: false,
            wrong_was_hurt: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
        }
    }
}

fn sulfur_state(entity: &Entity) -> SulfurState {
    let mob = entity.kind.mob().expect("a sulfur cube is a mob");
    let (p, v) = (entity.position, entity.delta);
    SulfurState {
        motion: [
            p.x.to_bits() as i64,
            p.y.to_bits() as i64,
            p.z.to_bits() as i64,
            v.x.to_bits() as i64,
            v.y.to_bits() as i64,
            v.z.to_bits() as i64,
            i64::from(entity.y_rot.to_bits() as i32),
            i64::from(mob.x_rot.to_bits() as i32),
        ],
        seed: entity.random.state(),
        state: [
            mob.health.to_bits() as i32,
            mob.hurt_time,
            mob.death_time,
            mob.no_action_time,
            mob.cube.size,
            mob.sulfur_cube.fuse,
            i32::from(entity.on_ground),
            mob.equipment.get(EquipmentSlot::Body).item,
        ],
    }
}

/// 这一刻分裂出来的小立方体，记下后移除，不让它们继续 tick（官方夹具里它们也不 tick）。
///
/// The cubes split off this tick, removed once recorded so they never tick (nor do they in
/// the vanilla fixture).
fn take_children(
    level: &mut MobLevel,
    ticks: &mut BlockTicks,
    spawned: &[mc_bamboo_blocks::entity::EntityPublic],
) -> Vec<[i64; 7]> {
    let mut world = World::new(level, ticks);
    let mut out = Vec::new();
    for public in spawned {
        let Some(entity) = world.entity(public.uid) else {
            continue;
        };
        let Some(mob) = entity.kind.mob() else {
            continue;
        };
        out.push([
            entity.position.x.to_bits() as i64,
            entity.position.y.to_bits() as i64,
            entity.position.z.to_bits() as i64,
            i64::from(entity.y_rot.to_bits() as i32),
            i64::from(mob.cube.size),
            i64::from(mob.health.to_bits() as i32),
            i64::from(mob.age),
        ]);
        world.with_entity_mut(public.uid, &mut |entity| entity.discard());
    }
    out
}

/// 官方 Java 夹具里 `setItemSlot` 会跑 `collectEquipmentChanges`；这里等价地
/// 把物品写进 BODY 槽并重算原型派生值。
fn equip(mob: &mut mc_bamboo_blocks::entity::mob::Mob, item: i32) {
    sulfur_cube::collect_equipment_changes(mob, ItemStack::new(item, 1));
}

impl Report {
    pub(super) fn replay_sulfur_cube(&mut self, case: &SulfurCubeCase) {
        self.cases += 1;
        let mut level = case.level();
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let before = self.mismatches.len();
        let tempt = case.name.starts_with("sulfur_cube_tempt");
        let baby = case.name == "sulfur_cube_tempt_baby";
        let grow = case.name.starts_with("sulfur_cube_grow");
        let split = case.name.starts_with("sulfur_cube_split");
        if case.name == "sulfur_cube_split_peaceful" {
            level.facts.difficulty = 0;
        }
        let mut entity = Entity::by_mob_type(MobType::SulfurCube, Vec3::new(0.5, 61.0, 0.5));
        entity.id = case.first_id;
        entity.random = JavaRandom::new(case.seed);
        entity.y_rot = 0.0;
        entity.set_uuid([0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 2]);
        entity.with_mob(|me, mob| {
            mob.y_head_rot = 0.0;
            mob.y_body_rot = 0.0;
            mob.cube.move_y_rot = 0.0;
            // regular 原型的 GRAVITY 不受影响；夹具里没有属性修饰，重力是 0.08。
            mob.attributes
                .set_base_for_oracle(mc_bamboo_data::registries::attribute::GRAVITY, 0.08);
            if grow || baby {
                // 官方 `setSize(1, true)` 顺带 `setBaby(true)`，再 `setAge(-2)`：立方体的尺寸不看年龄。
                // Vanilla's `setSize(1, true)` also runs `setBaby(true)`, then `setAge(-2)`; a
                // cube's box ignores the age.
                sulfur_cube::set_size(me, mob, 1, true);
                if grow {
                    mob.age = -2;
                }
            } else {
                let large = case.name == "sulfur_cube_split_large";
                sulfur_cube::set_size(me, mob, if large { 5 } else { 2 }, true);
            }
            let body = match case.name.as_str() {
                "sulfur_cube_hurt_block" | "sulfur_cube_swallow" | "sulfur_cube_interact" => {
                    Some(mc_bamboo_data::items::DIRT)
                }
                "sulfur_cube_hot" => Some(mc_bamboo_data::items::MAGMA_BLOCK),
                "sulfur_cube_explosive" | "sulfur_cube_fuse" | "sulfur_cube_split_primed" => {
                    Some(mc_bamboo_data::items::TNT)
                }
                _ => None,
            };
            if let Some(item) = body {
                equip(mob, item);
            }
            if matches!(
                case.name.as_str(),
                "sulfur_cube_fuse" | "sulfur_cube_split_primed"
            ) {
                sulfur_cube::prime(me, mob, false);
            }
        });
        // 官方夹具用不带种子的构造随机源，两边都直接把这一行放表里，
        // 不重放构造时的 UUID / yRot 取数。
        let id = entity.id;
        assert!(level.entities.admit_row(entity.split()));
        let _ = level.entities.take_spawn_snapshots();
        let mut tracking = EntityTracking::default();
        let sound_source = mc_bamboo_blocks::LegacyRandom::new(12345);
        let break_test = self.break_test.clone();
        let interact = case.name == "sulfur_cube_interact";
        if tempt {
            let mut player = super::skeleton_death::player_view();
            player.uid = case.first_id + 1024;
            player.uuid = Some(((1_u128 << 64) | 3).to_be_bytes());
            level.players.push(player);
        }
        if interact || grow {
            level.game_event_listeners.observed = Some(Vec::new());
        }
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick != 0 {
                ticks.set_time(1000 + tick as i64);
                if tempt {
                    use mc_bamboo_data::items;
                    let item = if baby { items::SLIME_BALL } else { items::DIRT };
                    let dx = if tick < 17 {
                        5.0
                    } else if tick < 23 {
                        0.95
                    } else {
                        -5.0
                    };
                    let pos = level.entities.get(id).unwrap().position;
                    let player = &mut level.players[0];
                    player.position = Vec3::new(pos.x + dx, 61.0, pos.z);
                    player.main_hand = if tick < 35 { item } else { items::AIR };
                    player.off_hand = if tick >= 41 && break_test.as_deref() != Some("sulfur_tempt")
                    {
                        item
                    } else {
                        items::AIR
                    };
                }
                let mut world = World::new(&mut level, &mut ticks);
                if tick == 5 && case.name.starts_with("sulfur_cube_hurt") {
                    use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
                    world.hurt_mob(id, DamageSource::environment(DamageKind::Fall), 2.0);
                }
                if tick == 5 && split {
                    world.with_entity_mut(id, &mut |entity| {
                        entity.with_mob(|_, mob| mob.health = 0.0);
                    });
                }
                if interact && let Some(held) = interact_held(tick) {
                    world.interact_mob(id, &interact_request(case.first_id, held));
                }
                world.tick_entities();
            }
            let events = level.entities.take_mob_events();
            if grow {
                let sounds: Vec<[i64; 7]> = events
                    .iter()
                    .flat_map(|(_, list)| list.iter())
                    .filter_map(|event| match event {
                        mc_bamboo_blocks::entity::mob::MobEvent::Sound {
                            sound,
                            volume,
                            pitch,
                            position,
                            hostile,
                            ..
                        } => Some(super::honey::sound_row(
                            i32::from(mc_bamboo_data::sounds::sound_event(sound)),
                            if *hostile {
                                mc_bamboo_data::sounds::HOSTILE
                            } else {
                                mc_bamboo_data::sounds::NEUTRAL
                            },
                            *position,
                            *volume,
                            *pitch,
                        )),
                        _ => None,
                    })
                    .collect();
                if Some(&sounds) != expected.sounds.as_ref() {
                    self.mismatch(format!(
                        "{} tick {tick} sounds: official {:?}, bamboo {sounds:?}",
                        case.name, expected.sounds
                    ));
                }
            }
            let _ = event_packets(&events, || sound_source.next_long());
            let public = level.entities.public_at(id).cloned();
            if let Some(public) = &public
                && tick != 0
            {
                let snapshot = Snapshot::of(public);
                let _ = tracking.tracked_for_oracle(&snapshot).step(
                    &snapshot,
                    snapshot.needs_sync,
                    false,
                );
            }
            let label = format!("{} tick {tick}", case.name);
            if public.is_none() != expected.gone {
                self.mismatch(format!(
                    "{label} gone: official {}, bamboo {}",
                    expected.gone,
                    public.is_none()
                ));
            }
            if tempt {
                let running = level.entities.get(id).map(|entity| {
                    let mob = entity.kind.mob().unwrap();
                    mob.goals
                        .running_names_of(mob)
                        .contains(&"SulfurCubeTemptGoal")
                });
                if running != expected.tempted {
                    self.mismatch(format!(
                        "{label} tempted: official {:?}, bamboo {running:?}",
                        expected.tempted
                    ));
                }
            }
            let mut ours = level.entities.get(id).map(|entity| sulfur_state(&entity));
            // 三处改坏确认：每一处都故意改掉被逐刻比较的一个字段。
            if let Some(state) = &mut ours {
                match break_test.as_deref() {
                    Some("sulfur_cube_fuse") => state.state[5] = state.state[5].saturating_add(1),
                    Some("sulfur_cube_size") => state.state[4] = 1,
                    Some("sulfur_cube_body") => state.state[7] = 0,
                    _ => {}
                }
            }
            if ours != expected.state {
                self.mismatch(format!(
                    "{label} state: official {:?}, bamboo {ours:?}",
                    expected.state
                ));
            }
            // 这一刻新生成的实体数（爆炸掉落的物品）。 / Entities spawned this tick (blast drops).
            let snapshots = level.entities.take_spawn_snapshots();
            let spawned = snapshots.len() as i32;
            if interact || grow {
                let events: Vec<String> = level
                    .game_event_listeners
                    .observed
                    .as_mut()
                    .map(std::mem::take)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(event, at, context)| super::game_event_line(event, at, &context))
                    .collect();
                if Some(&events) != expected.events.as_ref() {
                    self.mismatch(format!(
                        "{label} game events: official {:?}, bamboo {events:?}",
                        expected.events
                    ));
                }
            }
            if interact {
                let drops: Vec<[i64; 5]> = snapshots
                    .iter()
                    .filter_map(|snap| match &snap.kind {
                        KindPublic::Item { stack, .. } => Some([
                            i64::from(stack.item),
                            i64::from(stack.count),
                            snap.position.x.to_bits() as i64,
                            snap.position.y.to_bits() as i64,
                            snap.position.z.to_bits() as i64,
                        ]),
                        _ => None,
                    })
                    .collect();
                if Some(&drops) != expected.drops.as_ref() {
                    self.mismatch(format!(
                        "{label} drops: official {:?}, bamboo {drops:?}",
                        expected.drops
                    ));
                }
                let chance = level.entities.get(id).map(|entity| {
                    entity.kind.mob().map_or(0, |mob| {
                        mob.equipment.drop_chance(EquipmentSlot::Body).to_bits() as i32
                    })
                });
                if chance != expected.body_chance {
                    self.mismatch(format!(
                        "{label} body drop chance: official {:?}, bamboo {chance:?}",
                        expected.body_chance
                    ));
                }
            }
            if split {
                let splits = take_children(&mut level, &mut ticks, &snapshots);
                if Some(&splits) != expected.splits.as_ref() {
                    self.mismatch(format!(
                        "{label} splits: official {:?}, bamboo {splits:?}",
                        expected.splits
                    ));
                }
            }
            if spawned != expected.spawned {
                self.mismatch(format!(
                    "{label} spawned: official {}, bamboo {spawned}",
                    expected.spawned
                ));
            }
            let level_seed = level.random.source().seed();
            if level_seed != expected.level_seed {
                self.mismatch(format!(
                    "{label} level random: official {}, bamboo {level_seed}",
                    expected.level_seed
                ));
            }
            self.steps += 1;
            if self.mismatches.len() >= self.show {
                break;
            }
        }
        self.label_break(before, &[("sulfur_tempt", "sulfur_cube_tempt")], &case.name);
        println!("{}: {} ticks", case.name, case.frames.len());
    }

    pub(super) fn replay_sulfur_cube_save(&mut self, case: &SulfurCubeSaveCase) {
        use mc_bamboo_blocks::entity::mob::nbt;
        self.cases += 1;
        let label = format!("sulfur cube save item {} fuse {}", case.item, case.fuse);
        let official = match mc_bamboo_nbt::parse_snbt(&case.nbt) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: SNBT does not parse: {error:?}"));
                return;
            }
        };
        let mut entity = Entity::by_mob_type(MobType::SulfurCube, Vec3::default());
        if let Err(error) = nbt::load_into(&mut entity, &official) {
            self.mismatch(format!("{label}: load failed: {error:?}"));
            return;
        }
        let ours = match nbt::write_mob(&entity.split()) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: save failed: {error:?}"));
                return;
            }
        };
        let reloaded = match mc_bamboo_nbt::parse_snbt(&case.reloaded) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("{label}: reloaded SNBT does not parse: {error:?}"));
                return;
            }
        };
        for key in SAVE_KEYS {
            let expected =
                super::small_mob::save_field(&reloaded, key).map(super::small_mob::canonical_tag);
            let actual =
                super::small_mob::save_field(&ours, key).map(super::small_mob::canonical_tag);
            if expected != actual {
                self.mismatch(format!(
                    "{label} {key}: official {expected:?}, bamboo {actual:?}"
                ));
            }
        }
    }
}
