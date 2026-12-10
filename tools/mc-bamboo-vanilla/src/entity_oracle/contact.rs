//! 实体碰火和岩浆的逐刻对拍。两侧只 tick 同一 ID 的实体。
//! Per-tick fire and lava contact, ticking the same entity ID on both sides.

use super::*;
use mc_bamboo_game::entity_tracking::{Snapshot, pairing_metadata};
use mc_bamboo_protocol::packet::play::EntityData;

#[derive(Debug, Deserialize)]
pub(super) struct Case {
    name: String,
    id: i32,
    tag: String,
    block: u32,
    east: u32,
    damage: f32,
    soundframes: Vec<Vec<[i32; 4]>>,
    snowframes: Vec<(i64, Vec<String>)>,
    frames: Vec<[i32; 8]>,
}

impl Report {
    pub(super) fn replay_contact(&mut self, case: &Case) -> Result<(), String> {
        self.cases += 1;
        let tag = mc_bamboo_nbt::parse_snbt(&case.tag).map_err(|e| e.to_string())?;
        let row = mc_bamboo_blocks::archive::read_entity(&tag, case.id)
            .map_err(|e| e.to_string())?
            .ok_or("unknown contact entity")?;
        let pos = BlockPos::new(0, 64, 0);
        let mut level = PhysicsLevel::new(17);
        level.entities = Entities::with_next_id(case.id + 1);
        let row = level.entities.seed_loaded_row(row);
        level.blocks.insert(pos, BlockState(case.block));
        if case.east != 0 {
            level.blocks.insert(pos.east(), BlockState(case.east));
        }
        if !case.snowframes.is_empty() {
            level
                .blocks
                .insert(pos.below(), BlockState(mc_bamboo_data::blocks::STONE));
        }
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let uid = world.add_prepared_entity(row.into_entity());
        self.field(&case.name, "id", case.id, uid);
        world.with_entity_mut(uid, &mut |e| {
            e.random = JavaRandom::new(11);
            match &mut e.kind {
                EntityKind::Boat(boat) => boat.damage = case.damage,
                EntityKind::Minecart(cart) => cart.damage = case.damage,
                _ => {}
            }
        });
        if !case.snowframes.is_empty() {
            world.random().set_seed(17);
        }
        let mut last_hurt = 0;
        for (index, expected) in case.frames.iter().enumerate() {
            if index == 1 && case.snowframes.is_empty() {
                level.blocks.remove(&pos);
            }
            ticks.set_time(index as i64 + 1);
            let mut world = World::new(&mut level, &mut ticks);
            let Some(entity) = world.tick_one_entity_kept(uid) else {
                self.mismatch(format!("{} tick {}: missing entity", case.name, index + 1));
                break;
            };
            let effects = world.drain_effects();
            if let Some(sounds) = case.soundframes.get(index) {
                let actual: Vec<_> = effects
                    .iter()
                    .filter_map(|effect| match effect {
                        mc_bamboo_blocks::Effect::Sound {
                            sound,
                            source,
                            volume,
                            pitch,
                            ..
                        } => Some([
                            *sound,
                            i32::from(source.id()),
                            volume.to_bits() as i32,
                            pitch.to_bits() as i32,
                        ]),
                        _ => None,
                    })
                    .collect();
                self.field(
                    &format!("{} tick {}", case.name, index + 1),
                    "sounds",
                    sounds,
                    &actual,
                );
            }
            if let Some((seed, packets)) = case.snowframes.get(index) {
                let label = format!("{} tick {}", case.name, index + 1);
                self.field(&label, "level random", *seed, world.random().seed());
                let actual: Vec<_> = effects
                    .iter()
                    .filter_map(|effect| match effect {
                        mc_bamboo_blocks::Effect::Snowflake(flake) => {
                            Some(mc_bamboo_game::entity_tracking::snowflake_body(flake))
                        }
                        _ => None,
                    })
                    .collect();
                let expected: Vec<_> = packets.iter().map(|s| super::decor::decode(s)).collect();
                self.field(&label, "snowflake packets", expected, actual);
            }
            let health = match &entity.kind {
                EntityKind::ExperienceOrb(orb) => orb.health,
                EntityKind::Item(item) => item.health,
                _ => -1,
            };
            let damage = match &entity.kind {
                EntityKind::Boat(boat) => boat.damage,
                EntityKind::Minecart(cart) => cart.damage,
                _ => 0.0,
            };
            let fire = entity.remaining_fire_ticks;
            let removed = entity.removed;
            let row = entity.split();
            let snap = Snapshot::of(&row.public);
            let flag = pairing_metadata(&snap)
                .iter()
                .any(|v| matches!(v, EntityData::SharedFlags(n) if n & 1 != 0));
            let hurt = snap.sync_velocity || snap.outside_sync.hurt != last_hurt;
            last_hurt = snap.outside_sync.hurt;
            self.steps += 1;
            self.field(
                &format!("{} tick {}", case.name, index + 1),
                "fire, flag, hurt, removed, health, damage, east snow, snow",
                *expected,
                [
                    fire,
                    i32::from(flag),
                    i32::from(hurt),
                    i32::from(removed),
                    health,
                    damage.to_bits() as i32,
                    i32::from(
                        world
                            .block_state(pos.east())
                            .is(mc_bamboo_data::blocks::POWDER_SNOW),
                    ),
                    i32::from(
                        world
                            .block_state(pos)
                            .is(mc_bamboo_data::blocks::POWDER_SNOW),
                    ),
                ],
            );
        }
        Ok(())
    }
}
