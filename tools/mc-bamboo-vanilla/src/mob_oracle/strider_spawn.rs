//! 炽足兽 `finalizeSpawn` 的两种骑手（僵尸猪灵 / 小炽足兽）对拍：世界随机源末态和
//! 生成的实体表逐位比较。
//!
//! 官方夹具直接调 `Strider.finalizeSpawn(NATURAL, null)` 再 `addFreshEntityWithPassengers`；
//! 这里按同样的种子重放 Bamboo 的 `finalize_spawn_with_group` + `finish_jockeys`。
//!
//! Replay of the two riders of `Strider.finalizeSpawn` (zombified piglin / baby strider):
//! the final level random and the spawned entity table are compared bit for bit.

use mc_bamboo_blocks::{
    EntityStore, LevelRandom,
    entity::{
        Entity,
        mob::{MobType, spawn},
    },
};
use mc_bamboo_core::Vec3;
use mc_bamboo_protocol::packet::play::EquipmentSlot;
use serde::Deserialize;

use super::*;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Case {
    name: String,
    seed: i64,
    monsters: bool,
    world_seed: i64,
    initial_seed: i64,
    rows: Vec<[i64; 12]>,
}

impl Case {
    fn level(&self) -> MobLevel {
        let mut rules = mc_bamboo_blocks::BlockGameRules::vanilla();
        rules.spawn_monsters = self.monsters;
        MobLevel {
            raid: None,
            blocks: Default::default(),
            random: LevelRandom::new(self.seed),
            loot_sequences: mc_bamboo_loot::RandomSequences::new(0),
            looting: Vec::new(),
            rules,
            facts: ZombieFacts {
                difficulty: 2,
                ..ZombieFacts::default()
            },
            natural_spawn: None,
            biome: None,
            redstone: mc_bamboo_blocks::RedstoneMemory::default(),
            block_entities: mc_bamboo_blocks::BlockEntities::default(),
            block_events: mc_bamboo_blocks::BlockEvents::default(),
            game_event_listeners: Default::default(),
            warden_warnings: Default::default(),
            darkness_ticks: 0,
            poi: mc_bamboo_world::poi::PoiStore::new(),
            entities: EntityStore::with_next_id(1 << 24),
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

impl Report {
    pub(super) fn replay_strider_spawn(&mut self, case: &Case) {
        self.cases += 1;
        let mut level = case.level();
        let mut ticks = mc_bamboo_blocks::BlockTicks::default();
        let world_seed = {
            let mut world = World::new(&mut level, &mut ticks);
            if world.random().seed() != case.initial_seed {
                self.mismatch(format!(
                    "{} initial seed: official {}, bamboo {}",
                    case.name,
                    case.initial_seed,
                    world.random().seed()
                ));
            }
            let mut entity =
                world.prepare_entity(Entity::by_mob_type(MobType::Strider, Vec3::default()));
            // 官方夹具的 `snapTo(0.5, 63.5, 0.5, 30, 0)`。
            // The fixture's `snapTo(0.5, 63.5, 0.5, 30, 0)`.
            entity.position = Vec3::new(0.5, 63.5, 0.5);
            entity.old_position = entity.position;
            entity.y_rot = 30.0;
            entity.with_mob(|_, mob| {
                mob.x_rot = 0.0;
                mob.y_rot_o = 30.0;
                mob.x_rot_o = 0.0;
                mob.y_head_rot = 30.0;
                mob.y_body_rot = 30.0;
            });
            let mut group = None;
            spawn::finalize_spawn_with_group(&mut world, MobType::Strider, &mut entity, &mut group);
            let uid = world.add_prepared_entity(entity);
            world.finish_jockeys(uid);
            world.random().seed()
        };
        let mut rows = Vec::new();
        for entity in level.entities.iter() {
            let Some(mob) = entity.kind.mob() else {
                continue;
            };
            let vehicle = entity
                .vehicle
                .and_then(|uid| level.entities.get(uid))
                .and_then(|vehicle| vehicle.kind.mob().map(|mob| mob.mob_type.entity_type()))
                .map_or(-1, i64::from);
            rows.push([
                i64::from(mob.mob_type.entity_type()),
                entity.position.x.to_bits() as i64,
                entity.position.y.to_bits() as i64,
                entity.position.z.to_bits() as i64,
                i64::from(entity.y_rot.to_bits() as i32),
                i64::from(mob.health.to_bits() as i32),
                i64::from(mob.equipment.get(EquipmentSlot::MainHand).item),
                i64::from(mob.is_baby()),
                i64::from(mob.equipment.get(EquipmentSlot::Saddle).item),
                mob.attributes
                    .value(mc_bamboo_data::registries::attribute::FOLLOW_RANGE)
                    .to_bits() as i64,
                i64::from(mob.left_handed),
                vehicle,
            ]);
        }
        // 官方是 `addFreshEntityWithPassengers` 的顺序（父实体、骑手），Bamboo 的实体表
        // 按 ID 排，两边都是先父后骑手。
        // Vanilla lists `addFreshEntityWithPassengers` order (parent, rider); Bamboo's
        // table is id-ordered, also parent first.
        if rows != case.rows {
            self.mismatch(format!(
                "{} entities: official {:?}, bamboo {rows:?}",
                case.name, case.rows
            ));
        }
        if world_seed != case.world_seed {
            self.mismatch(format!(
                "{} world seed: official {}, bamboo {world_seed}",
                case.name, case.world_seed
            ));
        }
    }
}
