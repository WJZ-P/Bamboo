//! 生物真实死亡读 `DeathLootTable` / `DeathLootTableSeed` 的官方对拍。
//!
//! 官方侧用真的 `Mob.load` + `Mob.hurtServer` 杀死生物，收集全部掉落物、死前/死后存档的
//! `DeathLootTable` / `DeathLootTableSeed` 与世界随机源；Bamboo 侧用相同输入重放并逐项比对。
//!
//! Official oracle for real mob deaths reading `DeathLootTable` / `DeathLootTableSeed`:
//! loads NBT, kills the mob, and compares dropped items, pre/post-death saved keys and
//! the level random seed.

use std::collections::HashMap;

use mc_bamboo_blocks::{
    BlockEntities, BlockEvents, BlockTicks, EntityStore, LevelRandom, World,
    archive::tag,
    entity::{
        Entity,
        ctx::PlayerView,
        mob::{DamageKind, DamageSource, MobType, nbt as mob_nbt},
    },
};
use mc_bamboo_core::Vec3;
use mc_bamboo_nbt::Tag;
use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct DeathLootCase {
    name: String,
    mob: String,
    table: Option<String>,
    seed: i64,
    by_player: bool,
    before_table: Option<String>,
    before_seed: i64,
    after_table: Option<String>,
    after_seed: i64,
    items: Vec<String>,
    level_seed: i64,
}

#[derive(Debug, PartialEq)]
struct DeathLootResult {
    before_table: Option<String>,
    before_seed: i64,
    after_table: Option<String>,
    after_seed: i64,
    items: Vec<String>,
    level_seed: i64,
}

fn mob_type_of(name: &str) -> MobType {
    match name {
        "zombie" => MobType::Zombie,
        "cow" => MobType::Cow,
        "pig" => MobType::Pig,
        "villager" => MobType::Villager,
        "skeleton" => MobType::Skeleton,
        "horse" => MobType::Horse,
        other => panic!("unknown death_loot mob {other}"),
    }
}

fn killer_player() -> PlayerView {
    PlayerView {
        main_arm_right: true,
        fall_flying: false,
        shoulder_left: None,
        shoulder_right: None,
        uuid: Some(((1_u128 << 64) | 99_u128).to_be_bytes()),
        uid: (1 << 24) + 1024,
        yaw: 0.0,
        pitch: 0.0,
        position: Vec3::new(1.5, 64.0, 0.5),
        delta: Vec3::default(),
        width: 0.6,
        height: 1.8,
        eye_height: 1.62,
        health: 20.0,
        look_direction: Vec3::view_vector(0.0, 0.0),
        gaze_disguise: false,
        piglin_safe_armor: false,
        alive: true,
        spectator: false,
        game_mode: 0,
        mining_fatigue: None,
        creative: false,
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

fn read_saved_loot(tag: &Tag) -> (Option<String>, i64) {
    let table = match tag::field(tag, "DeathLootTable") {
        Some(Tag::String(s)) => Some(s.clone()),
        _ => None,
    };
    let seed = tag::long_or(tag, "DeathLootTableSeed", 0);
    (table, seed)
}

impl Report {
    pub(super) fn replay_death_loot(&mut self, case: &DeathLootCase) {
        self.cases += 1;
        self.steps += 1;
        let mut level = MobLevel {
            raid: None,
            blocks: HashMap::new(),
            random: LevelRandom::new(1),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: vec![0],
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
            players: if case.by_player {
                vec![killer_player()]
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

        let mut entity = Entity::by_mob_type(mob_type_of(&case.mob), Vec3::new(0.5, 64.0, 0.5));
        let mut entries = vec![
            (
                "Pos".to_owned(),
                Tag::List(vec![Tag::Double(0.5), Tag::Double(64.0), Tag::Double(0.5)]),
            ),
            ("UUID".to_owned(), Tag::IntArray(vec![1, 2, 3, 4])),
            ("NoAI".to_owned(), Tag::Byte(1)),
        ];
        if let Some(table) = &case.table {
            entries.push(("DeathLootTable".to_owned(), Tag::String(table.clone())));
        }
        if case.seed != 0 {
            entries.push(("DeathLootTableSeed".to_owned(), Tag::Long(case.seed)));
        }
        mob_nbt::load_into(&mut entity, &Tag::Compound(entries)).expect("load mob");
        let before_saved = mob_nbt::write_mob(&entity.clone().split()).expect("save before");
        let (before_table, before_seed) = read_saved_loot(&before_saved);

        let id = {
            let mut world = World::new(&mut level, &mut ticks);
            let id = world.spawn_entity(entity);
            let source = if case.by_player {
                let p = killer_player();
                let mut src = DamageSource::player(p.uid, p.position, false);
                src.attacker_uuid = p.uuid;
                src
            } else {
                DamageSource::environment(DamageKind::Generic)
            };
            world.hurt_mob(id, source, 100.0);
            id
        };

        let after_saved = level
            .entities
            .get(id)
            .map(|e| mob_nbt::write_mob(&e.clone().split()).expect("save after"))
            .expect("dying mob still in store");
        let (after_table, after_seed) = read_saved_loot(&after_saved);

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

        let expected = DeathLootResult {
            before_table: case.before_table.clone(),
            before_seed: case.before_seed,
            after_table: case.after_table.clone(),
            after_seed: case.after_seed,
            items: case.items.clone(),
            level_seed: case.level_seed,
        };
        let ours = DeathLootResult {
            before_table,
            before_seed,
            after_table,
            after_seed,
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
