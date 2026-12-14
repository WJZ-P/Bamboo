//! 村民生活的逐刻场景：繁殖、恐慌召唤铁傀儡、两只村民传八卦（顺带分食物）、开关门、
//! 铁傀儡因声望打玩家。每刻逐只比较场景实体（含新生的幼崽、铁傀儡和扔出的物品）的
//! 大脑、位移、随机源、年龄、存粮和八卦，以及床的票数、门的状态和世界随机源。
//!
//! Villager-life tick scenes: breeding, panic golem summoning, two villagers gossiping
//! (and sharing food), doors, and an iron golem turning on a player over reputation.
//! Each tick compares every scene entity (newborns, golems and thrown items included):
//! brain, motion, random, age, food and gossip, plus bed tickets, door states and the
//! level random.

use super::*;
use mc_bamboo_blocks::entity::{
    JavaRandom,
    mob::{
        MobType,
        brain::memory::{MemoryType, MemoryValue, PositionTracker, WalkTarget},
        gossip::GossipType,
        villager_ai,
    },
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct VillagerLifeCase {
    name: String,
    clock_start: i64,
    base_time: i64,
    first_id: i32,
    player_id: i32,
    frames: Vec<LifeFrame>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LifeFrame {
    level_seed: i64,
    entities: Vec<LifeEntity>,
    poi_tickets: Vec<i32>,
    blocks: Vec<i32>,
}

#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct LifeEntity {
    id: i32,
    removed: bool,
    motion: Vec<i64>,
    #[serde(default)]
    seed: Option<i64>,
    #[serde(default)]
    brain: Option<String>,
    #[serde(default)]
    health: Option<i32>,
    #[serde(default)]
    target: Option<i32>,
    #[serde(default)]
    age: Option<i32>,
    #[serde(default)]
    food: Option<i32>,
    #[serde(default)]
    bread: Option<i32>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    gossips: Option<String>,
    #[serde(default)]
    follow_range: Option<i64>,
    #[serde(default)]
    left_handed: Option<bool>,
    #[serde(default)]
    goals: Option<String>,
    #[serde(default)]
    item: Option<i32>,
    #[serde(default)]
    count: Option<i32>,
    #[serde(default)]
    thrown: Option<bool>,
    #[serde(default)]
    pickup_delay: Option<i32>,
    #[serde(default)]
    hand: Option<String>,
    #[serde(default)]
    offers: Option<String>,
}

/// 场景用的 UUID：`(most, least)` 大端拼起来。
fn uuid(most: u64, least: u64) -> [u8; 16] {
    let mut out = [0_u8; 16];
    out[..8].copy_from_slice(&most.to_be_bytes());
    out[8..].copy_from_slice(&least.to_be_bytes());
    out
}

/// `GossipContainer.CODEC` 的顺序，和 Java 一侧的 `gossipText` 逐字相同。
fn gossip_text(gossips: Option<&mc_bamboo_blocks::entity::mob::gossip::Gossips>) -> String {
    let Some(gossips) = gossips else {
        return String::new();
    };
    gossips
        .unpack()
        .iter()
        .map(|entry| {
            let words: Vec<i32> = entry
                .target
                .chunks(4)
                .map(|chunk| i32::from_be_bytes(chunk.try_into().unwrap_or([0; 4])))
                .collect();
            format!(
                "{},{},{},{}/{}/{}",
                words[0],
                words[1],
                words[2],
                words[3],
                entry.kind.name(),
                entry.value
            )
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// 交易表的紧凑文本，和 Java 一侧的 `lifeOffersText` 逐字相同；还没生成是 `null`。
fn offers_text(offers: Option<&[mc_bamboo_protocol::merchant::MerchantOffer]>) -> String {
    let Some(offers) = offers else {
        return "null".to_owned();
    };
    offers
        .iter()
        .map(|offer| {
            let mut text = format!("{}*{}", offer.base_cost_a.item, offer.base_cost_a.count);
            if let Some(b) = &offer.cost_b {
                text.push_str(&format!("+{}*{}", b.item, b.count));
            }
            text.push_str(&format!(
                ">{}*{}/{}/{}/{}/{}/{}",
                offer.result.item,
                offer.result.count,
                offer.uses,
                offer.max_uses,
                offer.xp,
                offer.price_multiplier.to_bits() as i32,
                offer.special_price_diff
            ));
            text
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn motion_bits(entity: &Entity, x_rot: f32) -> Vec<i64> {
    let (p, v) = (entity.position, entity.delta);
    vec![
        p.x.to_bits() as i64,
        p.y.to_bits() as i64,
        p.z.to_bits() as i64,
        v.x.to_bits() as i64,
        v.y.to_bits() as i64,
        v.z.to_bits() as i64,
        i64::from(entity.y_rot.to_bits() as i32),
        i64::from(x_rot.to_bits() as i32),
    ]
}

/// 和 Java 一侧逐字段相同的一只实体的快照。
fn snapshot(level: &MobLevel, entity: &Entity) -> LifeEntity {
    let mut out = LifeEntity {
        id: entity.id,
        removed: entity.removed,
        ..LifeEntity::default()
    };
    match &entity.kind {
        mc_bamboo_blocks::entity::EntityKind::Mob(mob) => {
            out.motion = motion_bits(entity, mob.x_rot);
            out.seed = Some(entity.random.state());
            out.brain = Some(super::brain::dump(level, entity));
            out.health = Some(mob.health.to_bits() as i32);
            out.target = Some(mob.target.unwrap_or(-1));
            if mob.mob_type == MobType::Villager {
                out.age = Some(mob.age);
                out.food = Some(i32::from(mob.villager.food_level));
                out.bread = Some(
                    mob.villager
                        .inventory
                        .count_item(mc_bamboo_data::items::BREAD),
                );
                out.kind = Some(
                    mc_bamboo_data::villager::type_name(mob.villager.kind)
                        .unwrap_or("")
                        .to_owned(),
                );
                out.gossips = Some(gossip_text(mob.villager.gossips.as_deref()));
                let hand = mob
                    .equipment
                    .get(mc_bamboo_protocol::packet::play::EquipmentSlot::MainHand);
                out.hand = Some(format!("{}*{}", hand.item, hand.count));
                out.offers = Some(offers_text(mob.villager.offers.as_deref()));
            }
            if mob.mob_type == MobType::IronGolem {
                let range = mob
                    .attributes
                    .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE);
                out.follow_range = Some(range.to_bits() as i64);
                out.left_handed = Some(mob.left_handed);
                out.goals = Some(format!(
                    "{}|{}",
                    mob.goals.running_names_of(mob).join(" "),
                    mob.target_goals.running_names_of(mob).join(" ")
                ));
            }
        }
        mc_bamboo_blocks::entity::EntityKind::Item(item) => {
            out.motion = motion_bits(entity, 0.0);
            out.item = Some(item.stack.item);
            out.count = Some(item.stack.count);
            out.pickup_delay = Some(item.pickup_delay);
        }
        _ => out.motion = motion_bits(entity, 0.0),
    }
    out
}

/// 照 Java `lifeVillager` 的初值：朝向全 0、种子、UUID `(0, id - firstId + 1)`、洗牌种子、
/// 传感器延迟 1。
fn place_villager(
    level: &mut MobLevel,
    ticks: &mut BlockTicks,
    first_id: i32,
    position: Vec3,
    seed: i64,
    setup: &mut dyn FnMut(&mut mc_bamboo_blocks::entity::mob::Mob),
) -> i32 {
    place_villager_aged(level, ticks, first_id, position, seed, false, setup)
}

/// [`place_villager`]，`baby` 为真时照 Java 先 `setAge(-24000)`（换幼崽尺寸、`refreshBrain`）。
fn place_villager_aged(
    level: &mut MobLevel,
    ticks: &mut BlockTicks,
    first_id: i32,
    position: Vec3,
    seed: i64,
    baby: bool,
    setup: &mut dyn FnMut(&mut mc_bamboo_blocks::entity::mob::Mob),
) -> i32 {
    let mut entity = Entity::by_mob_type(MobType::Villager, position);
    let mut world = World::new(level, ticks);
    let game_time = world.game_time();
    entity.with_mob(|me, mob| {
        if baby {
            let (width, height, eye) = MobType::Villager.dimensions(true);
            me.dimensions = (width, height);
            mob.age = -24_000;
            mob.eye_height = eye;
            villager_ai::refresh_brain_offline(me, mob);
        }
        villager_ai::register_brain_goals(mob, &world, game_time);
    });
    let id = world.spawn_entity(entity);
    world.with_entity_mut(id, &mut |entity| {
        entity.y_rot = 0.0;
        entity.old_position = position;
        entity.random = JavaRandom::new(seed);
        entity.with_mob(|me, mob| {
            me.set_uuid(uuid(0, (1 + me.id - first_id) as u64));
            mob.x_rot = 0.0;
            mob.y_rot_o = 0.0;
            mob.x_rot_o = 0.0;
            mob.y_head_rot = 0.0;
            mob.y_head_rot_o = 0.0;
            mob.y_body_rot = 0.0;
            mob.y_body_rot_o = 0.0;
            if let Some(brain) = mob.brain.as_mut() {
                brain.seed_shuffles(me.random.state());
                for sensor in &mut brain.sensors {
                    sensor.time_to_tick = 1;
                }
            }
            setup(mob);
        });
    });
    id
}

fn plain_mob(
    level: &mut MobLevel,
    ticks: &mut BlockTicks,
    kind: MobType,
    position: Vec3,
    seed: i64,
    least: u64,
    no_ai: bool,
) -> i32 {
    let mut world = World::new(level, ticks);
    let id = world.spawn_entity(Entity::by_mob_type(kind, position));
    world.with_entity_mut(id, &mut |entity| {
        entity.y_rot = 0.0;
        entity.old_position = position;
        entity.random = JavaRandom::new(seed);
        entity.with_mob(|me, mob| {
            me.set_uuid(uuid(0, least));
            mob.no_ai = no_ai;
            mob.x_rot = 0.0;
            mob.y_rot_o = 0.0;
            mob.x_rot_o = 0.0;
            mob.y_head_rot = 0.0;
            mob.y_head_rot_o = 0.0;
            mob.y_body_rot = 0.0;
            mob.y_body_rot_o = 0.0;
        });
    });
    id
}

/// 带大脑的非村民（猪灵、铜傀儡）：[`plain_mob`] 之外，照 Java 播种洗牌、传感器延迟 1。
fn brain_mob(
    level: &mut MobLevel,
    ticks: &mut BlockTicks,
    kind: MobType,
    position: Vec3,
    seed: i64,
    least: u64,
) -> i32 {
    let id = plain_mob(level, ticks, kind, position, seed, least, false);
    World::new(level, ticks).with_entity_mut(id, &mut |entity| {
        entity.with_mob(|me, mob| {
            if let Some(brain) = mob.brain.as_mut() {
                brain.seed_shuffles(me.random.state());
                for sensor in &mut brain.sensors {
                    sensor.time_to_tick = 1;
                }
            }
        });
    });
    id
}

/// 一格宽的走廊，中间一扇关着的橡木门（村民 / 猪灵 / 铜傀儡开门场景共用）。
fn door_corridor(
    blocks_map: &mut std::collections::HashMap<BlockPos, BlockState>,
    watch_blocks: &mut Vec<BlockPos>,
) {
    use mc_bamboo_blocks::state::{DOUBLE_BLOCK_HALF, DoubleBlockHalf};
    use mc_bamboo_data::blocks;
    let stone = BlockState(blocks::STONE);
    for z in 1..=4 {
        for y in 64..=65 {
            blocks_map.insert(BlockPos::new(-1, y, z), stone);
            blocks_map.insert(BlockPos::new(1, y, z), stone);
        }
    }
    let lower = BlockState(blocks::OAK_DOOR)
        .with(
            mc_bamboo_blocks::state::HORIZONTAL_FACING,
            mc_bamboo_core::Direction::North,
        )
        .with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower);
    let upper = lower.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper);
    blocks_map.insert(BlockPos::new(0, 64, 3), lower);
    blocks_map.insert(BlockPos::new(0, 65, 3), upper);
    watch_blocks.push(BlockPos::new(0, 64, 3));
    watch_blocks.push(BlockPos::new(0, 65, 3));
}

impl Report {
    /// 重放一个村民生活场景；改坏自检时把这一场的不一致都标上改坏名，事后清掉改坏开关。
    ///
    /// Replays one villager-life scene; under a break self-test the scene's mismatches
    /// are labelled with the break name, and the tamper switch is cleared afterwards.
    pub(super) fn replay_villager_life(&mut self, case: &VillagerLifeCase) {
        let before = self.mismatches.len();
        self.replay_villager_life_frames(case);
        villager_ai::set_life_tamper("");
        if let Some(name) = self.break_test.clone()
            && name.starts_with("villager_life_")
        {
            for message in &mut self.mismatches[before..] {
                *message = format!("{name}: {message}");
            }
        }
    }

    fn replay_villager_life_frames(&mut self, case: &VillagerLifeCase) {
        use mc_bamboo_blocks::state::{BED_PART, BedPart, DOUBLE_BLOCK_HALF, DoubleBlockHalf};
        use mc_bamboo_core::Direction;
        use mc_bamboo_data::{blocks, items};
        use mc_bamboo_protocol::item::ItemStack;

        self.cases += 1;
        let break_test = self.break_test.clone();
        villager_ai::set_life_tamper(break_test.as_deref().unwrap_or(""));
        let name = case.name.as_str();
        let full = name == "villager_life_breed_full";
        let breed = full || name == "villager_life_breed";
        let golem = name == "villager_life_golem";
        let four = name == "villager_life_gossip_four";
        let social = four || name == "villager_life_gossip_golem";
        let gossip = social || name == "villager_life_gossip";
        let square = name == "villager_life_meet_square";
        let meet = square || name == "villager_life_meet_walk";
        let door = name == "villager_life_door";
        let defend = name == "villager_life_defend";
        let show_trades = name == "villager_life_show_trades";
        let piglin_door = name == "villager_life_piglin_door";
        let golem_door = name == "villager_life_copper_golem_door";
        let kids_tag = name == "villager_life_kids_tag";
        let kids_bed = name == "villager_life_kids_bed";
        let kids = kids_tag || kids_bed;

        let stone = BlockState(blocks::STONE);
        let mut blocks_map = std::collections::HashMap::new();
        for x in -15..=15 {
            for z in -15..=15 {
                blocks_map.insert(BlockPos::new(x, 63, z), stone);
            }
        }
        let mut watch_pois = Vec::new();
        let mut watch_blocks = Vec::new();
        if meet {
            let bell = BlockPos::new(0, 64, 1);
            blocks_map.insert(bell, BlockState(blocks::BELL));
            watch_pois.push(bell);
            if square {
                for x in -3_i32..=3 {
                    for z in -3_i32..=3 {
                        if x.abs().max(z.abs()) == 3 {
                            for y in 0..2 {
                                blocks_map.insert(BlockPos::new(x, 64 + y, 1 + z), stone);
                            }
                        }
                    }
                }
            }
        }
        if breed {
            let bed = BlockState(blocks::RED_BED)
                .with(mc_bamboo_blocks::state::HORIZONTAL_FACING, Direction::North);
            for &x in if full { &[0, 3][..] } else { &[0, 3, -3][..] } {
                let head = BlockPos::new(x, 64, 5);
                blocks_map.insert(head, bed.with(BED_PART, BedPart::Head));
                blocks_map.insert(BlockPos::new(x, 64, 6), bed.with(BED_PART, BedPart::Foot));
                watch_pois.push(head);
            }
        }
        if kids {
            // 一张床：村庄 POI，也是小孩蹦的床。
            // One bed: a village POI and the bed the kids jump on.
            let bed = BlockState(blocks::RED_BED)
                .with(mc_bamboo_blocks::state::HORIZONTAL_FACING, Direction::North);
            let head = BlockPos::new(0, 64, 4);
            blocks_map.insert(head, bed.with(BED_PART, BedPart::Head));
            blocks_map.insert(BlockPos::new(0, 64, 5), bed.with(BED_PART, BedPart::Foot));
            watch_pois.push(head);
        }
        if piglin_door || golem_door {
            door_corridor(&mut blocks_map, &mut watch_blocks);
        }
        if door {
            for z in 1..=4 {
                for y in 64..=65 {
                    blocks_map.insert(BlockPos::new(-1, y, z), stone);
                    blocks_map.insert(BlockPos::new(1, y, z), stone);
                }
            }
            let lower = BlockState(blocks::OAK_DOOR)
                .with(mc_bamboo_blocks::state::HORIZONTAL_FACING, Direction::North)
                .with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Lower);
            let upper = lower.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper);
            blocks_map.insert(BlockPos::new(0, 64, 3), lower);
            blocks_map.insert(BlockPos::new(0, 65, 3), upper);
            watch_blocks.push(BlockPos::new(0, 64, 3));
            watch_blocks.push(BlockPos::new(0, 65, 3));
        }

        let mut level = MobLevel {
            raid: None,
            blocks: blocks_map,
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            biome: None,
            rules: mc_bamboo_blocks::BlockGameRules::vanilla(),
            facts: ZombieFacts {
                clock: case.clock_start,
                difficulty: 2,
                can_see_sky: true,
                // Java 假世界的 `injectedBrightOutside` 缺省为真（铁傀儡送花要看它）。
                // The Java fake level's `injectedBrightOutside` defaults to true (the golem's
                // flower offer reads it).
                bright_outside: true,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: BlockEntities::default(),
            block_events: BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: Entities::with_next_id(case.first_id),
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
        };
        level.register_poi_from_blocks();
        let set_clock = |level: &mut MobLevel, clock: i64| {
            level.facts.clock = clock;
            level.facts.villager_activity = Some(mc_bamboo_blocks::sky::villager_activity(clock));
            level.facts.baby_villager_activity =
                Some(mc_bamboo_blocks::sky::baby_villager_activity(clock));
        };
        set_clock(&mut level, case.clock_start);
        let mut ticks = BlockTicks::default();
        ticks.set_time(case.base_time);

        let first_id = case.first_id;
        let mut scene: Vec<i32> = Vec::new();
        if breed {
            let b_id = first_id + 1;
            let a = place_villager(
                &mut level,
                &mut ticks,
                first_id,
                Vec3::new(0.5, 64.0, 0.5),
                71,
                &mut |mob| {
                    let _ = mob
                        .villager
                        .inventory
                        .add_item(ItemStack::new(items::BREAD, 3));
                    if let Some(brain) = mob.brain.as_mut() {
                        brain
                            .memories
                            .set(MemoryType::BreedTarget, MemoryValue::Entity(b_id));
                    }
                },
            );
            let b = place_villager(
                &mut level,
                &mut ticks,
                first_id,
                Vec3::new(2.5, 64.0, 0.5),
                73,
                &mut |mob| {
                    let _ = mob
                        .villager
                        .inventory
                        .add_item(ItemStack::new(items::BREAD, 3));
                },
            );
            scene.extend([a, b]);
        } else if golem {
            let slept = case.base_time - 100;
            for (x, z, seed) in [(0.5, 0.5, 71), (2.5, 0.5, 73), (0.5, 2.5, 79)] {
                let id = place_villager(
                    &mut level,
                    &mut ticks,
                    first_id,
                    Vec3::new(x, 64.0, z),
                    seed,
                    &mut |mob| {
                        if let Some(brain) = mob.brain.as_mut() {
                            brain
                                .memories
                                .set(MemoryType::LastSlept, MemoryValue::Long(slept));
                        }
                    },
                );
                scene.push(id);
            }
            scene.push(plain_mob(
                &mut level,
                &mut ticks,
                MobType::Husk,
                Vec3::new(6.5, 64.0, 0.5),
                101,
                4,
                true,
            ));
        } else if meet {
            let (dx, z) = if square { (1.5, -0.5) } else { (5.5, -7.5) };
            for (index, x) in [-dx, dx].into_iter().enumerate() {
                scene.push(place_villager(
                    &mut level,
                    &mut ticks,
                    first_id,
                    Vec3::new(x, 64.0, z),
                    71 + 2 * index as i64,
                    &mut |mob| {
                        if square {
                            mob.villager.gossips_mut().add(
                                uuid(0, 1001 + index as u64),
                                GossipType::MinorNegative,
                                100,
                            );
                        }
                    },
                ));
            }
        } else if name == "villager_life_gossip_decay" {
            scene.push(place_villager(
                &mut level,
                &mut ticks,
                first_id,
                Vec3::new(0.5, 64.0, 0.5),
                71,
                &mut |mob| {
                    mob.villager.last_gossip_decay = 1000;
                    let g = mob.villager.gossips_mut();
                    g.add(uuid(0, 1), GossipType::MajorPositive, 20);
                    g.add(uuid(0, 2), GossipType::MinorPositive, 2);
                    g.add(uuid(0, 3), GossipType::Trading, 4);
                    g.add(uuid(0, 4), GossipType::MajorNegative, 11);
                    g.add(uuid(0, 5), GossipType::MinorNegative, 8);
                },
            ));
        } else if gossip {
            let a_id = first_id;
            let b_id = first_id + 1;
            let a = place_villager(
                &mut level,
                &mut ticks,
                first_id,
                Vec3::new(0.5, 64.0, 0.5),
                71,
                &mut |mob| {
                    let gossips = mob.villager.gossips_mut();
                    gossips.add(uuid(0, 1001), GossipType::MajorNegative, 60);
                    gossips.add(uuid(0, 1017), GossipType::Trading, 25);
                    gossips.add(uuid(5, 6), GossipType::MinorPositive, 20);
                    gossips.add(uuid(0, 3), GossipType::MajorPositive, 20);
                    let _ = mob
                        .villager
                        .inventory
                        .add_item(ItemStack::new(items::BREAD, 30));
                    if let Some(brain) = mob.brain.as_mut() {
                        if social {
                            brain.memories.set(
                                MemoryType::LastSlept,
                                MemoryValue::Long(case.base_time - 100),
                            );
                        }
                        brain
                            .memories
                            .set(MemoryType::InteractionTarget, MemoryValue::Entity(b_id));
                    }
                },
            );
            let b = place_villager(
                &mut level,
                &mut ticks,
                first_id,
                Vec3::new(1.5, 64.0, 0.5),
                73,
                &mut |mob| {
                    mob.villager
                        .gossips_mut()
                        .add(uuid(0, 1033), GossipType::MinorNegative, 100);
                    if let Some(brain) = mob.brain.as_mut() {
                        if social {
                            brain.memories.set(
                                MemoryType::LastSlept,
                                MemoryValue::Long(case.base_time - 100),
                            );
                        }
                        brain
                            .memories
                            .set(MemoryType::InteractionTarget, MemoryValue::Entity(a_id));
                    }
                },
            );
            scene.extend([a, b]);
            if social {
                for i in 2..if four { 4 } else { 5 } {
                    scene.push(place_villager(
                        &mut level,
                        &mut ticks,
                        first_id,
                        Vec3::new(-4.5 + (i * 2) as f64, 64.0, 4.5),
                        71 + i * 2,
                        &mut |mob| {
                            if let Some(brain) = mob.brain.as_mut() {
                                brain.memories.set(
                                    MemoryType::LastSlept,
                                    MemoryValue::Long(case.base_time - 100),
                                );
                            }
                        },
                    ));
                }
            }
        } else if door {
            let v = place_villager(
                &mut level,
                &mut ticks,
                first_id,
                Vec3::new(0.5, 64.0, 0.5),
                71,
                &mut |mob| {
                    if let Some(brain) = mob.brain.as_mut() {
                        brain.memories.set(
                            MemoryType::WalkTarget,
                            MemoryValue::Walk(WalkTarget {
                                target: PositionTracker::at_block(BlockPos::new(0, 64, 6)),
                                speed: 0.5,
                                close_enough: 0,
                            }),
                        );
                    }
                },
            );
            // 第一刻就要寻路：`GroundPathNavigation.canUpdatePath` 要求站在地上。
            // The first tick already paths, and `canUpdatePath` needs the mob on the ground.
            World::new(&mut level, &mut ticks)
                .with_entity_mut(v, &mut |entity| entity.on_ground = true);
            scene.push(v);
        } else if defend {
            scene.push(plain_mob(
                &mut level,
                &mut ticks,
                MobType::IronGolem,
                Vec3::new(0.5, 64.0, 0.5),
                9200,
                1,
                false,
            ));
            let v = place_villager(
                &mut level,
                &mut ticks,
                first_id,
                Vec3::new(3.5, 64.0, 0.5),
                71,
                &mut |mob| {
                    mob.villager
                        .gossips_mut()
                        .add(uuid(1, 2), GossipType::MajorNegative, 100);
                },
            );
            scene.push(v);
            level
                .players
                .push(super::bat::player_view(case.player_id, [-9.5, 64.0, 0.5]));
        } else if show_trades {
            let armorer = mc_bamboo_data::villager::profession_id("minecraft:armorer").unwrap_or(0);
            scene.push(place_villager(
                &mut level,
                &mut ticks,
                first_id,
                Vec3::new(0.5, 64.0, 0.5),
                71,
                &mut |mob| {
                    mob.villager.profession = armorer;
                    mob.villager.level = 1;
                    mob.villager.finalized = true;
                    mob.villager.xp = 1;
                },
            ));
            let mut player = super::bat::player_view(case.player_id, [2.5, 64.0, 0.5]);
            player.main_hand = items::EMERALD;
            level.players.push(player);
        } else if piglin_door || golem_door {
            let kind = if piglin_door {
                MobType::Piglin
            } else {
                MobType::CopperGolem
            };
            let walker = brain_mob(
                &mut level,
                &mut ticks,
                kind,
                Vec3::new(0.5, 64.0, 0.5),
                71,
                1,
            );
            World::new(&mut level, &mut ticks).with_entity_mut(walker, &mut |entity| {
                // 第一刻就要寻路：`GroundPathNavigation.canUpdatePath` 要求站在地上。
                // The first tick already paths, and `canUpdatePath` needs the ground.
                entity.on_ground = true;
                entity.with_mob(|_, mob| {
                    if let Some(brain) = mob.brain.as_mut() {
                        if golem_door {
                            brain.memories.set(
                                MemoryType::TransportItemsCooldownTicks,
                                MemoryValue::Int(400),
                            );
                        }
                        brain.memories.set(
                            MemoryType::WalkTarget,
                            MemoryValue::Walk(WalkTarget {
                                target: PositionTracker::at_block(BlockPos::new(0, 64, 6)),
                                // 铜傀儡慢，用 1.0 才能在场景里走过门。
                                // The copper golem is slow; 1.0 gets it through the door.
                                speed: if golem_door { 1.0 } else { 0.5 },
                                close_enough: 0,
                            }),
                        );
                    }
                });
            });
            scene.push(walker);
        } else if kids_tag {
            for (x, z, seed) in [(0.5, 0.5, 71), (2.5, 0.5, 73), (0.5, -2.5, 79)] {
                scene.push(place_villager_aged(
                    &mut level,
                    &mut ticks,
                    first_id,
                    Vec3::new(x, 64.0, z),
                    seed,
                    true,
                    &mut |_| {},
                ));
            }
        } else if kids_bed {
            scene.push(place_villager_aged(
                &mut level,
                &mut ticks,
                first_id,
                Vec3::new(0.5, 64.0, 0.5),
                83,
                true,
                &mut |_| {},
            ));
        }

        let mut born_seed = 9000_i64;
        let mut seen_items = std::collections::HashSet::new();
        for (tick, expected) in case.frames.iter().enumerate() {
            if tick > 0 {
                let tick_i64 = tick as i64;
                ticks.set_time(case.base_time + tick_i64);
                set_clock(&mut level, case.clock_start + tick_i64);
                if show_trades
                    && tick == 70
                    && let Some(player) = level.players.first_mut()
                {
                    player.main_hand = items::COAL;
                }
                {
                    let mut world = World::new(&mut level, &mut ticks);
                    world.tick_entities();
                }
                // 这一刻新生的实体：和 Java 一样给定 UUID / 随机源，下一刻起一起跑。
                // Entities born this tick get the Java side's UUID / random.
                let mut born: Vec<i32> = level
                    .entities
                    .iter()
                    .map(|entity| entity.id)
                    .filter(|id| !scene.contains(id))
                    .collect();
                born.sort_unstable();
                for id in born {
                    let mut world = World::new(&mut level, &mut ticks);
                    world.with_entity_mut(id, &mut |entity| {
                        let is_child = entity
                            .kind
                            .mob()
                            .is_some_and(|mob| mob.mob_type == MobType::Villager);
                        let is_golem = entity
                            .kind
                            .mob()
                            .is_some_and(|mob| mob.mob_type == MobType::IronGolem);
                        if is_child || is_golem {
                            entity.random = JavaRandom::new(born_seed);
                            born_seed += 1;
                        }
                        entity.with_mob(|me, mob| {
                            me.set_uuid(uuid(0, (1 + me.id - first_id) as u64));
                            if is_child && let Some(brain) = mob.brain.as_mut() {
                                for sensor in &mut brain.sensors {
                                    sensor.time_to_tick = 1;
                                }
                                brain.seed_shuffles(me.random.state());
                            }
                        });
                    });
                    scene.push(id);
                }
            }

            let ours_level_seed = level.random.source().seed();
            if ours_level_seed != expected.level_seed {
                self.mismatch(format!(
                    "{} tick {tick} level random: official {}, bamboo {ours_level_seed}",
                    case.name, expected.level_seed
                ));
            }
            if scene.len() != expected.entities.len() {
                self.mismatch(format!(
                    "{} tick {tick} entity count: official {:?}, bamboo {:?}",
                    case.name,
                    expected
                        .entities
                        .iter()
                        .map(|entity| entity.id)
                        .collect::<Vec<_>>(),
                    scene
                ));
            }
            for (index, (&id, exp)) in scene.iter().zip(&expected.entities).enumerate() {
                let ours = match level.entities.get(id) {
                    Some(entity) => snapshot(&level, &entity),
                    None => LifeEntity {
                        id,
                        removed: true,
                        motion: exp.motion.clone(),
                        ..LifeEntity::default()
                    },
                };
                if ours.removed && exp.removed {
                    continue;
                }
                let mut ours_cmp = ours;
                // 掉落物只比位置和速度：朝向来自物品自己的随机源，两侧各自构造。
                // 死亡掉落（没有扔出者）的速度也来自那个随机源，只比出生那一帧的位置。
                // Items compare position and velocity only: the facing comes from the
                // item's own random, constructed separately on each side. Death drops (no
                // thrower) roll their velocity from it too, so only the birth position counts.
                if exp.item.is_some() {
                    let keep = if exp.thrown == Some(true) {
                        6
                    } else if seen_items.insert(id) {
                        3
                    } else {
                        0
                    };
                    ours_cmp.motion.truncate(keep);
                    let mut exp_motion = exp.motion.clone();
                    exp_motion.truncate(keep);
                    if ours_cmp.motion != exp_motion
                        || ours_cmp.item != exp.item
                        || ours_cmp.count != exp.count
                        || ours_cmp.pickup_delay != exp.pickup_delay
                        || ours_cmp.removed != exp.removed
                    {
                        self.mismatch(format!(
                            "{} tick {tick} entity {index} item: official {:?}, bamboo {:?}",
                            case.name, exp, ours_cmp
                        ));
                    }
                    continue;
                }
                if &ours_cmp != exp {
                    self.mismatch(format!(
                        "{} tick {tick} entity {index}: official {:?}, bamboo {:?}",
                        case.name, exp, ours_cmp
                    ));
                }
            }
            let ours_tickets: Vec<i32> = watch_pois
                .iter()
                .map(|&pos| {
                    if level.poi.get_type(pos).is_some() {
                        level.poi.free_tickets(pos)
                    } else {
                        -1
                    }
                })
                .collect();
            if ours_tickets != expected.poi_tickets {
                self.mismatch(format!(
                    "{} tick {tick} poi tickets: official {:?}, bamboo {ours_tickets:?}",
                    case.name, expected.poi_tickets
                ));
            }
            let ours_blocks: Vec<i32> = watch_blocks
                .iter()
                .map(|&pos| level.blocks.get(&pos).map_or(0, |state| state.0 as i32))
                .collect();
            if ours_blocks != expected.blocks {
                self.mismatch(format!(
                    "{} tick {tick} blocks: official {:?}, bamboo {ours_blocks:?}",
                    case.name, expected.blocks
                ));
            }
            self.steps += 1;
            if self.mismatches.len() >= self.show {
                return;
            }
        }
        // 摘要：最后一帧里的幼崽、铁傀儡、掉落物和带八卦的村民数，证明场景确实走到了生育、召唤和交换。
        // Summary of the last frame, proving births, summons and gossip actually happened.
        let last = case.frames.last().map_or(&[][..], |f| &f.entities[..]);
        let live = |e: &&LifeEntity| !e.removed;
        let block_changes = case
            .frames
            .windows(2)
            .filter(|pair| pair[0].blocks != pair[1].blocks)
            .count();
        println!(
            "{}: {} ticks compared, {block_changes} block changes, end: {} babies, {} golems, {} items, {} gossiping",
            case.name,
            case.frames.len(),
            last.iter()
                .filter(live)
                .filter(|e| e.age.is_some_and(|a| a < 0))
                .count(),
            last.iter()
                .filter(live)
                .filter(|e| e.goals.is_some())
                .count(),
            last.iter()
                .filter(live)
                .filter(|e| e.item.is_some())
                .count(),
            last.iter()
                .filter(live)
                .filter(|e| e.gossips.as_deref().is_some_and(|g| !g.is_empty()))
                .count(),
        );
    }
}
