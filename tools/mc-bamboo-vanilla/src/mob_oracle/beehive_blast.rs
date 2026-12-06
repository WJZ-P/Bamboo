//! 真实爆炸摧毁蜂巢 / 蜂箱放蜂的官方对拍。
//!
//! 核对官方 26.3 `BeehiveBlock.getDrops`（5 种爆炸来源先 `emptyAllLivingFromHive(null, state, EMERGENCY)`）
//! 与 `BeehiveBlock.onExplosionHit`（`super.onExplosionHit` 后 `angerNearbyBees`）的蜜蜂数量、
//! 精确位置位、NBT 字段、激怒目标、方块掉落和世界随机源种子。
//!
//! Official oracle for real explosions hitting a beehive / bee nest: checks released bee
//! count, exact position bits, NBT fields, anger target, block drops and level random seed.

use std::collections::HashMap;

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockState, BlockTicks, EntityStore, LevelRandom, World,
    archive::tag,
    behaviour::machines::beehive_entity::BeehiveEntity,
    entity::{
        Entity,
        ctx::PlayerView,
        mob::{DamageKind, DamageSource, MobType, nbt as mob_nbt},
    },
    state::{FACING, LEVEL_HONEY},
};
use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_nbt::Tag;
use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BeehiveBlastCase {
    name: String,
    bee_nest: bool,
    blocked: bool,
    with_player: bool,
    creative: bool,
    dead_player: bool,
    player_x: f64,
    player_z: f64,
    outside_bee: bool,
    hive_air: bool,
    bees: Vec<BeeSnapshot>,
    outside_target: i32,
    items: Vec<String>,
    level_seed: i64,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
struct BeeSnapshot {
    x_bits: i64,
    y_bits: i64,
    z_bits: i64,
    age: i32,
    health_bits: i32,
    has_nectar: bool,
    in_love: i32,
    no_gravity: bool,
    hive_pos: Vec<i32>,
    flower_pos: Vec<i32>,
    target: i32,
}

#[derive(Debug, PartialEq)]
struct BlastOutcome {
    hive_air: bool,
    bees: Vec<BeeSnapshot>,
    outside_target: i32,
    items: Vec<String>,
    level_seed: i64,
}

fn watcher_player(case: &BeehiveBlastCase) -> PlayerView {
    PlayerView {
        main_arm_right: true,
        fall_flying: false,
        shoulder_left: None,
        shoulder_right: None,
        uuid: Some(((1_u128 << 64) | 2_u128).to_be_bytes()),
        uid: (1 << 24) + 1024,
        yaw: 0.0,
        pitch: 0.0,
        position: Vec3::new(case.player_x, 62.0, case.player_z),
        delta: Vec3::default(),
        width: 0.6,
        height: 1.8,
        eye_height: 1.62,
        health: if case.dead_player { 0.0 } else { 20.0 },
        look_direction: Vec3::view_vector(0.0, 0.0),
        gaze_disguise: false,
        piglin_safe_armor: false,
        alive: !case.dead_player,
        spectator: false,
        game_mode: if case.creative { 1 } else { 0 },
        mining_fatigue: None,
        creative: case.creative,
        flying: false,
        explosion_knockback_resistance: 0.0,
        sneaking: false,
        sprinting: false,
        swimming: false,
        invisible: false,
        armor_cover: 0.0,
        main_hand: 0,
        off_hand: 0,
        combat: Default::default(),
        effects: Default::default(),
        team: None,
    }
}

fn hive_nbt() -> Tag {
    let occ1 = Tag::Compound(vec![
        (
            "entity_data".to_owned(),
            Tag::Compound(vec![
                ("id".to_owned(), Tag::String("minecraft:bee".to_owned())),
                ("HasNectar".to_owned(), Tag::Byte(1)),
                ("Health".to_owned(), Tag::Float(8.0)),
                ("InLove".to_owned(), Tag::Int(200)),
            ]),
        ),
        ("ticks_in_hive".to_owned(), Tag::Int(120)),
        ("min_ticks_in_hive".to_owned(), Tag::Int(2400)),
    ]);
    let occ2 = Tag::Compound(vec![
        (
            "entity_data".to_owned(),
            Tag::Compound(vec![
                ("id".to_owned(), Tag::String("minecraft:bee".to_owned())),
                ("Age".to_owned(), Tag::Int(-1000)),
            ]),
        ),
        ("ticks_in_hive".to_owned(), Tag::Int(100)),
        ("min_ticks_in_hive".to_owned(), Tag::Int(600)),
    ]);
    // 在巢里长大的幼蜂：`setBeeReleaseData` 把 -50 推到 0，按成年尺寸出巢。
    // A baby that grows up inside: `setBeeReleaseData` lifts -50 to 0, so it exits adult-sized.
    let occ3 = Tag::Compound(vec![
        (
            "entity_data".to_owned(),
            Tag::Compound(vec![
                ("id".to_owned(), Tag::String("minecraft:bee".to_owned())),
                ("Age".to_owned(), Tag::Int(-50)),
            ]),
        ),
        ("ticks_in_hive".to_owned(), Tag::Int(100)),
        ("min_ticks_in_hive".to_owned(), Tag::Int(600)),
    ]);
    Tag::Compound(vec![
        ("bees".to_owned(), Tag::List(vec![occ1, occ2, occ3])),
        ("flower_pos".to_owned(), Tag::IntArray(vec![2, 62, 2])),
    ])
}

fn snapshot_bee(entity: Entity) -> BeeSnapshot {
    let mob = entity.kind.mob().expect("bee is a mob");
    let target = mob.target.map(|uid| uid - ((1 << 24) + 1024)).unwrap_or(-1);
    let pos = entity.position;
    let saved = mob_nbt::write_mob(&entity.split()).expect("save bee");
    BeeSnapshot {
        x_bits: pos.x.to_bits() as i64,
        y_bits: pos.y.to_bits() as i64,
        z_bits: pos.z.to_bits() as i64,
        age: tag::int_or(&saved, "Age", 0),
        health_bits: tag::float_or(&saved, "Health", 0.0).to_bits() as i32,
        has_nectar: tag::bool_or(&saved, "HasNectar", false),
        in_love: tag::int_or(&saved, "InLove", 0),
        no_gravity: tag::bool_or(&saved, "NoGravity", false),
        hive_pos: tag::int_array(&saved, "hive_pos").to_vec(),
        flower_pos: tag::int_array(&saved, "flower_pos").to_vec(),
        target,
    }
}

impl Report {
    pub(super) fn replay_beehive_blast(&mut self, case: &BeehiveBlastCase) {
        self.cases += 1;
        self.steps += 1;
        let hive_pos = BlockPos::new(0, 62, 0);
        let mut blocks = HashMap::new();
        for x in -8..=8 {
            for z in -8..=8 {
                blocks.insert(
                    BlockPos::new(x, 61, z),
                    BlockState(mc_bamboo_data::blocks::BEDROCK),
                );
            }
        }
        let hive_block = if case.bee_nest {
            mc_bamboo_data::blocks::BEE_NEST
        } else {
            mc_bamboo_data::blocks::BEEHIVE
        };
        blocks.insert(
            hive_pos,
            BlockState(hive_block)
                .with(FACING, Direction::South)
                .with(LEVEL_HONEY, 3),
        );
        if case.blocked {
            blocks.insert(
                BlockPos::new(0, 62, 1),
                BlockState(mc_bamboo_data::blocks::BEDROCK),
            );
        }

        let mut level = MobLevel {
            raid: None,
            blocks,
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
            entities: EntityStore::with_next_id(1 << 24),
            players: if case.with_player {
                vec![watcher_player(case)]
            } else {
                Vec::new()
            },
            game: None,
            wrong_was_hurt: false,
            containers: Default::default(),
            container_open_counts: Default::default(),
            explosion_break: 0,
            shoulder: Default::default(),
            inhabited: HashMap::new(),
            mob_teams: HashMap::new(),
            short_hunger: false,
            ignore_bed_monsters: false,
        };
        let mut ticks = BlockTicks::default();
        ticks.set_time(1000);

        let outside_id = {
            let mut world = World::new(&mut level, &mut ticks);
            let hive = BeehiveEntity::read(hive_pos, &hive_nbt());
            world.set_block_entity(Box::new(hive));
            if case.outside_bee {
                let mut bee = Entity::by_mob_type(MobType::Bee, Vec3::new(4.5, 62.0, 0.5));
                bee.with_mob(|_, mob| mob.no_ai = true);
                Some(world.spawn_entity(bee))
            } else {
                None
            }
        };

        let center = Vec3::new(0.5, 62.0 + f64::from(0.98_f32) * 0.0625, -1.5);
        {
            let mut world = World::new(&mut level, &mut ticks);
            match case.name.as_str() {
                "beehive_blast_tnt"
                | "beehive_blast_tnt_blocked"
                | "beehive_blast_tnt_dead_player" => {
                    let tnt = Entity::primed_tnt(Vec3::new(0.5, 62.0, -1.5), 0.0)
                        .split()
                        .public;
                    world.explode_tnt(center, 4.0, Box::new(tnt), None);
                }
                "beehive_blast_tnt_minecart" => {
                    let cart = Entity::minecart(
                        mc_bamboo_blocks::entity::minecart::MinecartKind::Tnt,
                        center,
                    )
                    .split()
                    .public;
                    world.explode_minecart(center, 4.0, Box::new(cart), None);
                }
                "beehive_blast_creeper_player" | "beehive_blast_creeper_creative" => {
                    let creeper = Entity::by_mob_type(MobType::Creeper, center).split().public;
                    world.explode_mob_for_oracle(&creeper, center, 3.0);
                }
                "beehive_blast_wither" => {
                    let wither = Entity::by_mob_type(MobType::Wither, center).split().public;
                    world.explode_mob_for_oracle(&wither, center, 7.0);
                }
                "beehive_blast_wither_skull" => {
                    let skull_center = Vec3::new(0.5, 62.0 + f64::from(0.98_f32) * 0.0625, -0.5);
                    let skull = Entity::wither_skull(
                        &mc_bamboo_blocks::entity::wither_skull::WitherSkullShot {
                            position: skull_center,
                            direction: Vec3::new(0.0, 0.0, 1.0),
                            dangerous: false,
                            owner: None,
                            owner_uuid: None,
                            owner_y_rot: 0.0,
                            owner_x_rot: 0.0,
                        },
                    )
                    .split()
                    .public;
                    world.explode_mob_for_oracle(&skull, skull_center, 1.0);
                }
                "beehive_blast_end_crystal" => {
                    let crystal = Entity::new(
                        mc_bamboo_blocks::entity::EntityKind::EndCrystal(Box::default()),
                        center,
                    )
                    .split()
                    .public;
                    let damage = DamageSource::environment(DamageKind::Explosion);
                    world.explode_end_crystal_for_oracle(&crystal, center, damage);
                }
                "beehive_blast_bed" => {
                    world.explode_bad_respawn_point_for_oracle(center);
                }
                // `WindCharge.explode`：`TRIGGER` 交互，半径 1.2，方块留着但蜂巢照样激怒。
                // `WindCharge.explode`: `TRIGGER` interaction, radius 1.2; blocks stay and
                // the hive still angers its bees.
                "beehive_blast_wind_charge" => {
                    let variant = mc_bamboo_blocks::entity::wind_charge::WindChargeVariant::Player;
                    let wind_center = Vec3::new(0.5, 62.5, -0.5);
                    world.explode_wind_charge(
                        wind_center,
                        variant.radius(),
                        variant.knockback(),
                        1 << 24,
                        variant.entity_type(),
                        true,
                        variant.style(),
                        true,
                    );
                }
                other => panic!("unknown beehive_blast case {other}"),
            }
        }

        let hive_air = level
            .blocks
            .get(&hive_pos)
            .copied()
            .unwrap_or(BlockState::AIR)
            .is_air();
        let bees: Vec<BeeSnapshot> = level
            .entities
            .iter()
            .filter(|e| Some(e.id) != outside_id)
            .filter(|e| matches!(e.kind.mob(), Some(mob) if mob.mob_type == MobType::Bee))
            .map(snapshot_bee)
            .collect();
        let outside_target = outside_id
            .and_then(|id| level.entities.get(id))
            .and_then(|e| e.kind.mob().and_then(|mob| mob.target))
            .map(|uid| uid - ((1 << 24) + 1024))
            .unwrap_or(-1);
        let items: Vec<String> = level
            .entities
            .iter()
            .filter_map(|e| {
                e.ground().map(|ground| {
                    let name = mc_bamboo_data::items::ITEMS
                        .get(ground.stack.item as usize)
                        .map_or("unknown", |item| item.name);
                    format!("{name}x{}", ground.stack.count)
                })
            })
            .collect();

        let expected = BlastOutcome {
            hive_air: case.hive_air,
            bees: case.bees.clone(),
            outside_target: case.outside_target,
            items: case.items.clone(),
            level_seed: case.level_seed,
        };
        let ours = BlastOutcome {
            hive_air,
            bees,
            outside_target,
            items,
            level_seed: level.random.source().seed(),
        };
        if ours != expected {
            self.mismatch(format!(
                "{}: official {expected:?}, bamboo {ours:?}",
                case.name
            ));
        }
    }
}
