//! 单独推进方块实体，逐刻比较它在实体阶段结束后造成的位移与速度。
//! Advance block entities in isolation to compare the motion they impart after entity ticks.

use mc_bamboo_blocks::{PistonMoving, state::FACING};
use mc_bamboo_data::{blocks, items};

use super::*;

#[derive(Debug, Deserialize)]
pub(super) struct PushCase {
    kind: String,
    contact: bool,
    state: u32,
    moved: u32,
    extending: bool,
    source: bool,
    start: [f64; 3],
    frames: Vec<Vec<i64>>,
}

impl Report {
    pub(super) fn replay_push_order(
        &mut self,
        feet: &[[f64; 3]],
        order: &[usize],
        reentered: bool,
    ) {
        let mut level = PhysicsLevel::new(1);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let ids: Vec<_> = feet
            .iter()
            .map(|&[x, y, z]| {
                world.spawn_entity(Entity::ground_item(
                    Vec3::new(x, y, z),
                    ItemStack::new(items::STONE, 1),
                ))
            })
            .collect();
        if reentered {
            let id = ids[0];
            let [x, y, z] = feet[0];
            for destination in [Vec3::new(x + 32.0, y, z), Vec3::new(x, y, z)] {
                let mut entity = world
                    .take_entity_for_oracle(id)
                    .expect("live order fixture");
                entity.position = destination;
                world.put_entity_for_oracle(entity);
            }
        }
        let actual = world.piston_query_order(mc_bamboo_blocks::Aabb::new(
            -0.1, 64.0, -0.1, 0.1, 65.0, 0.1,
        ));
        self.cases += 1;
        self.steps += 1;
        let Some(expected) = order
            .iter()
            .map(|i| ids.get(*i).copied())
            .collect::<Option<Vec<_>>>()
        else {
            self.mismatch(format!(
                "invalid entity indices in official push order {order:?}"
            ));
            return;
        };
        if actual != expected {
            self.mismatch(format!(
                "push order (reentered={reentered}): expected {expected:?}, got {actual:?}"
            ));
        }
    }

    pub(super) fn replay_block_push(&mut self, case: &PushCase) -> Result<(), String> {
        self.cases += 1;
        let pos = BlockPos::new(16, 64, 0);
        let mut level = PhysicsLevel::new(1);
        let state = BlockState(case.state);
        level.blocks.insert(pos, state);
        let mut ticks = BlockTicks::new();
        let start = Vec3::new(case.start[0], case.start[1], case.start[2]);
        let mut entity = match case.kind.as_str() {
            "falling" => Entity::falling_block(pos, BlockState(blocks::SAND)),
            "boat" | "boat_rider" => {
                Entity::boat(mc_bamboo_data::registries::entity_type::OAK_BOAT, start)
            }
            "lid_shulker" => {
                Entity::by_mob_type(mc_bamboo_blocks::entity::mob::MobType::Shulker, start)
            }
            "cactus" | "cow" => Entity::cow(start),
            "tnt" => Entity::primed_tnt(start, 0.0),
            _ => Entity::ground_item(start, ItemStack::new(items::STONE, 1)),
        };
        entity.position = start;
        entity.old_position = start;
        entity.on_ground = case.kind == "honey" && case.contact;
        if case.kind == "cactus" {
            level
                .blocks
                .insert(pos.offset(1, 0, 0), BlockState(blocks::CACTUS));
        }
        if case.kind == "lid_shulker" {
            let mut rng = JavaRandom::new(17);
            let support = BlockPos::containing(start).offset(
                rng.next_int_bounded(17) - 8,
                rng.next_int_bounded(17) - 9,
                rng.next_int_bounded(17) - 8,
            );
            level.blocks.insert(support, BlockState(blocks::STONE));
        }
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_entity(entity);
        let rider = if case.kind == "boat_rider" {
            let rider = world.spawn_entity(Entity::cow(start));
            world.with_entity_mut(id, &mut |boat| {
                if let EntityKind::Boat(data) = &mut boat.kind {
                    data.passengers.push(rider);
                }
            });
            world.with_entity_mut(rider, &mut |cow| cow.vehicle = Some(id));
            Some(rider)
        } else {
            None
        };
        world.begin_entity_tick();
        world.with_listed_entity_mut(id, &mut |entity| {
            if case.kind == "lid_shulker" {
                entity.random = JavaRandom::new(17);
            } else {
                entity.delta = Vec3::new(0.125, -0.375, 0.25);
            }
        });
        if case.kind.starts_with("lid") {
            let mut lid = ShulkerBoxEntity::new(pos);
            lid.trigger_event(1, 1);
            world.set_block_entity(Box::new(lid));
        } else {
            world.set_block_entity(Box::new(PistonMoving::from_facts(
                pos,
                BlockState(case.moved),
                state.get(FACING).id() as u8,
                case.extending,
                case.source,
                0,
                0,
            )));
        }
        for (index, expected) in case.frames.iter().enumerate() {
            let tick = index + 1;
            ticks.set_time(tick as i64);
            let mut world = World::new(&mut level, &mut ticks);
            if case.kind.starts_with("lid") && tick == 11 {
                world.with_block_entity::<ShulkerBoxEntity, _>(pos, |lid, _| {
                    lid.trigger_event(1, 0)
                });
            }
            world.tick_block_entities();
            let (previous, progress) = if case.kind.starts_with("lid") {
                let lid = world
                    .block_entity::<ShulkerBoxEntity>(pos)
                    .ok_or("missing lid")?;
                (lid.progress(0.0).to_bits(), lid.progress(1.0).to_bits())
            } else {
                let (_, _, _, _, progress, previous) = world
                    .block_entity::<PistonMoving>(pos)
                    .ok_or("missing piston")?
                    .observed_facts();
                (previous, progress)
            };
            let me = world.entity(id).ok_or("missing pushed entity")?;
            let mut actual = vec![
                me.position.x.to_bits() as i64,
                me.position.y.to_bits() as i64,
                me.position.z.to_bits() as i64,
                me.delta.x.to_bits() as i64,
                me.delta.y.to_bits() as i64,
                me.delta.z.to_bits() as i64,
                i64::from(previous),
                i64::from(progress),
            ];
            if case.kind == "cactus" {
                actual.push(i64::from(me.kind.mob().unwrap().health.to_bits()));
            }
            if let Some(rider) = rider {
                let cow = world.entity(rider).ok_or("missing pushed rider")?;
                actual.extend(
                    [
                        cow.position.x,
                        cow.position.y,
                        cow.position.z,
                        cow.delta.x,
                        cow.delta.y,
                        cow.delta.z,
                    ]
                    .map(|v| v.to_bits() as i64),
                );
            }
            self.steps += 1;
            if actual != *expected {
                self.mismatch(format!(
                    "block push {} contact={} tick {}: expected {expected:?}, got {actual:?}",
                    case.kind, case.contact, tick
                ));
            }
        }
        Ok(())
    }
}
