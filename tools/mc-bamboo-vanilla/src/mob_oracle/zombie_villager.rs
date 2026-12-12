//! 僵尸村民逐刻对拍：感染、治疗（含铁栏杆 / 床加速）、日晒和存档往返。
//!
//! 官方一侧在假世界里逐刻 `commonTick` + `tick` 并记实体表、世界随机源和
//! 世界事件；这里用同一份方块和种子重放，按原始位比较。
//!
//! Zombie-villager tick comparison: infection, curing (with iron bars / beds),
//! sunburn and save round trips. Vanilla ticks a fake level; the replay uses the
//! same blocks and seeds and compares raw bits.

use mc_bamboo_blocks::entity::{
    Entity, JavaRandom,
    mob::{DamageSource, MobType, nbt},
};
use mc_bamboo_core::Vec3;
use mc_bamboo_nbt::Tag;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Case {
    name: String,
    difficulty: i32,
    blocks: Vec<[i32; 4]>,
    infection: bool,
    cure: bool,
    sunburn: bool,
    frames: Vec<Frame>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Frame {
    entities: Vec<EntityFrame>,
    level_events: Vec<Vec<i32>>,
    drops: Vec<[i64; 5]>,
    seed: i64,
    removed: usize,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct EntityFrame {
    #[serde(rename = "type")]
    entity_type: String,
    x: i64,
    y: i64,
    z: i64,
    health: i32,
    fire: i32,
    effects: usize,
    #[serde(default)]
    converting: bool,
    #[serde(default)]
    conversion_time: i32,
    #[serde(default)]
    level: i32,
    #[serde(default)]
    xp: i32,
    #[serde(default)]
    reputation: i32,
    #[serde(default)]
    prices: Vec<[i32; 4]>,
    #[serde(default)]
    inventory: Vec<[i32; 4]>,
}

const CURER: [u8; 16] = ((3_u128 << 64) | 4).to_be_bytes();

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SaveCase {
    #[allow(dead_code, reason = "只用于调试信息")]
    name: String,
    nbt: String,
    reloaded: String,
}

/// 官方 `ZombieVillager.addAdditionalSaveData` 的七个键。
const SAVE_KEYS: &[&str] = &[
    "VillagerData",
    "VillagerDataFinalized",
    "Offers",
    "Gossips",
    "ConversionTime",
    "ConversionPlayer",
    "Xp",
];

impl Case {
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
                difficulty: self.difficulty,
                sky_darken: 0,
                bright_outside: self.sunburn,
                can_see_sky: self.sunburn,
                monsters_burn: false,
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
            entities: Entities::with_next_id(1 << 24),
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

fn equip_patient(mob: &mut Mob, binding: bool) {
    use mc_bamboo_data::{items, registries::data_component_type::ENCHANTMENTS};
    use mc_bamboo_protocol::{
        components::{ComponentPatch, ComponentValue, PatchEntry},
        packet::play::EquipmentSlot,
    };
    for (slot, item) in [
        (EquipmentSlot::Head, items::IRON_HELMET),
        (EquipmentSlot::Feet, items::IRON_BOOTS),
    ] {
        let mut stack = ItemStack::new(item, 1);
        if binding {
            let id = mc_bamboo_loot::enchantment_id("minecraft:binding_curse").unwrap();
            let mut patch = ComponentPatch::default();
            patch.put(
                ENCHANTMENTS,
                PatchEntry::Set(ComponentValue::Enchantments(vec![(id, 1)])),
            );
            (stack.added, stack.removed) = patch.to_opaque();
        }
        mob.equipment.set(slot, stack);
    }
    mob.equipment.set(
        EquipmentSlot::Chest,
        ItemStack::new(items::IRON_CHESTPLATE, 1),
    );
    mob.equipment.set(
        EquipmentSlot::MainHand,
        ItemStack::new(items::IRON_SWORD, 1),
    );
    mob.equipment.set_drop_chance(
        EquipmentSlot::MainHand,
        mc_bamboo_blocks::entity::mob::equipment::GUARANTEED_DROP_CHANCE,
    );
}

fn collect_events(world: &mut World, events: &mut Vec<Vec<i32>>) {
    for effect in world.drain_effects() {
        if let mc_bamboo_blocks::Effect::LevelEvent {
            event, pos, data, ..
        } = effect
        {
            events.push(vec![event, pos.x, pos.y, pos.z, data]);
        }
    }
}

impl Report {
    pub(super) fn replay_zombie_villager(&mut self, case: &Case) {
        let before = self.mismatches.len();
        self.compare_conversion(case);
        self.label_break(
            before,
            &[
                ("zv_binding", "zombie_villager_cure_equipment"),
                ("zv_origin", "zombie_villager_infect"),
                ("zv_no_roll", "zombie_villager_infect"),
                ("zv_no_weakness", "zombie_villager_cure"),
                ("zv_cure_radius", "zombie_villager_cure"),
            ],
            &case.name,
        );
    }

    fn compare_conversion(&mut self, case: &Case) {
        self.cases += 1;
        let mut level = case.level();
        if case.name.ends_with("_discount") {
            let mut player = super::bat::player_view((1 << 24) + 1024, [4.5, 61.0, 0.5]);
            player.uuid = Some(CURER);
            level.players.push(player);
        }
        if self.break_test.as_deref() == Some("zv_cure_radius") && case.name.ends_with("_bars") {
            level
                .blocks
                .remove(&mc_bamboo_core::BlockPos::new(-4, 61, 0));
        }
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);
        let mut removed =
            usize::from(case.infection && case.difficulty != 1 && !case.name.ends_with("_false"));
        let mut level_events: Vec<Vec<i32>> = Vec::new();
        let primary;
        let break_test = self.break_test.as_deref();
        if case.infection {
            let mut source =
                DamageSource::environment(mc_bamboo_blocks::entity::mob::DamageKind::MobAttack)
                    .with_non_player_cause(true)
                    .with_zombie_attacker();
            source.attacker_type = Some(MobType::Zombie.entity_type());
            source.position = Some(Vec3::new(
                if break_test == Some("zv_origin") {
                    0.5
                } else {
                    2.5
                },
                61.0,
                0.5,
            ));
            source.zombie_silent = case.name.ends_with("_quiet_zombie_hard");
            // 官方夹具把僵尸随机源重置成 1 / 0：`nextBoolean()` 分别是真 / 假。
            // The Java fixture reseeds the zombie to 1 / 0, whose `nextBoolean()`
            // is true / false respectively.
            if case.name.ends_with("_false") {
                source = source.with_villager_conversion_roll(true);
            } else if case.name.ends_with("_true") {
                source = source.with_villager_conversion_roll(false);
            }
            // 改坏确认 1：普通难度不抽 nextBoolean / 不走转化分支。
            // Breakage 1: skip the NORMAL roll and the conversion branch.
            if break_test == Some("zv_no_roll") && case.difficulty == 2 {
                source.villager_conversion_roll = None;
                source.attacker_is_zombie = false;
            }
            {
                let mut world = World::new(&mut level, &mut ticks);
                primary = world.spawn_entity(Entity::by_mob_type(
                    MobType::Villager,
                    Vec3::new(0.5, 61.0, 0.5),
                ));
            }
            // 官方 `hurtServer` 的 `die` 当场走 `convertTo`：用精确上下文
            // 直接跑一次死亡路径，转化命令立即落地。
            {
                level.entities.begin_tick();
                let mut world = World::new(&mut level, &mut ticks);
                if case.name.ends_with("_quiet_victim_hard") {
                    world.with_entity_mut(primary, &mut |entity| {
                        entity.kind.mob_mut().unwrap().silent = true
                    });
                }
                let _ = world.hurt_mob(primary, source, 20.0);
                collect_events(&mut world, &mut level_events);
            }
            // Bamboo 的 `discard()` 只标位，实体表要等下一次 tick 才清掉；
            // 夹具这里按官方 `convertTo` 的时序立刻从表里移除。
            // Bamboo's `discard()` only marks the row; the store drops it at the
            // next tick. The fixture removes it here to match `convertTo`.
            if case.difficulty != 1 && !case.name.ends_with("_false") {
                level.entities.remove(primary);
            }
            // 转化命令在 `begin/end_entity_tick` 之间生成的新实体进入 pending，
            // 夹具里手动收一次，和 Java 同一刻就可见。
            // The conversion command adds the new entity to the pending list;
            // flush it here so both sides see it on the same tick.
            level.entities.end_tick();
            level.entities.with_mut(primary, |entity| {
                entity.random = JavaRandom::new(0x0DDB1A5E5BAD5EED);
                let _ = mc_bamboo_blocks::entity::mob::insecure_uuid(&mut entity.random);
                let _ = entity.random.next_float();
                for rate in [20, 20, 20, 20, 20, 20, 20, 40, 200] {
                    let _ = entity.random.next_int_bounded(rate);
                }
            });
        } else {
            {
                let mut world = World::new(&mut level, &mut ticks);
                primary = world.spawn_entity(Entity::by_mob_type(
                    MobType::ZombieVillager,
                    Vec3::new(0.5, 61.0, 0.5),
                ));
            }
            level.entities.with_mut(primary, |entity| {
                entity.random = JavaRandom::new(134);
                // 两边在第一个治疗刻前对齐随机源，使本刻必定扫描加速方块。
                // Align the fixture randoms so the first cure tick scans for blocks.
                let _ = mc_bamboo_blocks::entity::mob::insecure_uuid(&mut entity.random);
                let _ = entity
                    .random
                    .next_int_bounded(mc_bamboo_data::villager::PROFESSIONS.len() as i32);
                let _ = entity.random.next_float();
                for rate in [20, 20, 20, 20, 20, 20, 20, 40, 200] {
                    let _ = entity.random.next_int_bounded(rate);
                }
                entity.with_mob(|_, mob| {
                    mob.no_ai = true;
                    if case.name.ends_with("_equipment") {
                        equip_patient(mob, break_test != Some("zv_binding"));
                    }
                    if case.cure
                        && (!case.name.ends_with("no_weakness")
                            || break_test == Some("zv_no_weakness"))
                    {
                        mc_bamboo_blocks::entity::mob::zombie_villager::start_converting(
                            mob,
                            Some(CURER),
                            30,
                            case.difficulty,
                        );
                    }
                });
            });
        }
        for (tick, expected) in case.frames.iter().enumerate() {
            if case.infection && removed > 0 && tick == 0 {
                // 替身在下一帧才加入夹具的追踪表。感染事件在死亡回调内当场发出。
                // The fixture tracks the replacement next frame. Infection fires inside the kill callback.
                if level_events != expected.level_events {
                    self.mismatch(format!(
                        "{} infection: official {:?}, bamboo {level_events:?}",
                        case.name, expected.level_events
                    ));
                }
                level_events.clear();
                self.steps += 1;
                continue;
            }
            if tick > 0 {
                ticks.set_time(1000 + tick as i64);
                let mut world = World::new(&mut level, &mut ticks);
                world.tick_entities();
                collect_events(&mut world, &mut level_events);
            }
            let mut ours = frame_of(&level, case, &level_events, &mut removed, tick == 0);
            let mut expected = expected.clone();
            if case.infection {
                // 感染场景只比实体类型、转化数据和移除数：官方假世界的死亡
                // 尸体不移动，Bamboo 的实体表里会走击退 / 死亡动画。
                // Infection scenes compare entity kinds, conversion data and
                // removals; the Java fixture's corpse does not move.
                for frame in [&mut ours, &mut expected] {
                    for entity in &mut frame.entities {
                        entity.x = 0;
                        entity.y = 0;
                        entity.z = 0;
                    }
                }
            }
            if ours != expected {
                self.mismatch(format!(
                    "{} tick {tick}: official {expected:?}, bamboo {ours:?}",
                    case.name
                ));
            }
            level_events.clear();
            self.steps += 1;
            if self.mismatches.len() >= self.show {
                return;
            }
        }
    }

    pub(super) fn replay_zombie_villager_save(&mut self, case: &SaveCase) {
        self.cases += 1;
        let official = match mc_bamboo_nbt::parse_snbt(&case.nbt) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!(
                    "zombie villager save: SNBT does not parse: {error:?}"
                ));
                return;
            }
        };
        let mut entity = Entity::by_mob_type(MobType::ZombieVillager, Vec3::default());
        if let Err(error) = nbt::load_into(&mut entity, &official) {
            self.mismatch(format!("zombie villager save: load failed: {error:?}"));
            return;
        }
        if self.break_test.as_deref() == Some("zombie_villager_save") {
            // 改坏确认：等级加一，存档对拍应报 `VillagerData` 不一致。
            entity.with_mob(|_, mob| mob.villager.level += 1);
        }
        let ours = match nbt::write_mob(&entity.split()) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("zombie villager save: write failed: {error:?}"));
                return;
            }
        };
        let reloaded = match mc_bamboo_nbt::parse_snbt(&case.reloaded) {
            Ok(tag) => tag,
            Err(error) => {
                self.mismatch(format!("zombie villager save: reloaded SNBT: {error:?}"));
                return;
            }
        };
        for key in SAVE_KEYS {
            let expected = field(&reloaded, key).map(canonical);
            let actual = field(&ours, key).map(canonical);
            if expected != actual {
                self.mismatch(format!(
                    "zombie villager save {key}: official {expected:?}, bamboo {actual:?}"
                ));
            }
        }
    }
}

/// 官方只记 `tracked` 列表里没被移除的实体；Bamboo 从实体表里按 ID 升序列出。
fn frame_of(
    level: &MobLevel,
    case: &Case,
    level_events: &[Vec<i32>],
    removed: &mut usize,
    first: bool,
) -> Frame {
    let entities: Vec<EntityFrame> = level
        .entities
        .iter()
        .filter(|entity| !entity.removed)
        .filter_map(|entity| {
            let mob = entity.kind.mob()?;
            let mut frame = EntityFrame {
                entity_type: mob.mob_type.name().to_owned(),
                x: entity.position.x.to_bits() as i64,
                y: entity.position.y.to_bits() as i64,
                z: entity.position.z.to_bits() as i64,
                health: mob.health.to_bits() as i32,
                fire: entity.remaining_fire_ticks,
                effects: mob.effects.len(),
                converting: false,
                conversion_time: 0,
                level: 0,
                xp: 0,
                reputation: 0,
                prices: Vec::new(),
                inventory: Vec::new(),
            };
            if mob.mob_type == MobType::Villager && case.name.ends_with("_equipment") {
                for slot in 0..8 {
                    let stack = mob.villager.inventory.get(slot);
                    if !stack.is_empty() {
                        frame.inventory.push([
                            slot as i32,
                            stack.item,
                            stack.count,
                            mc_bamboo_blocks::entity::arrow::enchantment_level(
                                &stack,
                                "minecraft:binding_curse",
                            ),
                        ]);
                    }
                }
            }
            if mob.mob_type == MobType::Villager && case.name.ends_with("_discount") {
                let mut healed = mob.villager.clone();
                frame.reputation = healed.reputation(&CURER);
                healed.offers = Some(super::villager::price_offers());
                healed.update_special_prices(frame.reputation, None);
                frame.prices =
                    super::villager::quoted_prices(healed.offers.as_deref().unwrap_or_default());
            }
            if mob.mob_type == MobType::ZombieVillager {
                frame.converting = mob.zombie_villager.converting;
                frame.conversion_time = mob.zombie_villager.conversion_time;
                frame.level = mob.villager.level;
                frame.xp = mob.villager.xp;
            }
            Some(frame)
        })
        .collect();
    // 官方 `removed` 累计的是被丢弃的 `tracked` 实体；Bamboo 里移除的实体
    // 从表里删掉，第一刻按场景的转化分支记 1。
    if !first
        && case.cure
        && entities
            .iter()
            .any(|entity| entity.entity_type == MobType::Villager.name())
    {
        *removed = 1;
    } else if first {
        *removed = 0;
    }
    let living = || level.entities.iter().filter(|entity| !entity.removed);
    let seed = if case.infection {
        0
    } else {
        living()
            .find(|e| {
                e.kind
                    .mob()
                    .is_some_and(|mob| mob.mob_type == MobType::ZombieVillager)
            })
            .map_or(0, |e| e.random.state())
    };
    let drops = living()
        .filter_map(|e| {
            let mc_bamboo_blocks::entity::EntityKind::Item(item) = &e.kind else {
                return None;
            };
            Some([
                i64::from(item.stack.item),
                i64::from(item.stack.count),
                e.position.x.to_bits() as i64,
                e.position.y.to_bits() as i64,
                e.position.z.to_bits() as i64,
            ])
        })
        .collect();
    Frame {
        drops,
        entities,
        level_events: level_events.to_vec(),
        seed,
        removed: *removed,
    }
}

fn canonical(tag: &Tag) -> Tag {
    super::small_mob::canonical_tag(tag)
}

fn field<'a>(tag: &'a Tag, key: &str) -> Option<&'a Tag> {
    match tag {
        Tag::Compound(entries) => entries
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value),
        _ => None,
    }
}
