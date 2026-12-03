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
    frames: Vec<[i64; 8]>,
}

impl Report {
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
            "cow" => Entity::cow(start),
            "tnt" => Entity::primed_tnt(start, 0.0),
            _ => Entity::ground_item(start, ItemStack::new(items::STONE, 1)),
        };
        entity.position = start;
        entity.old_position = start;
        entity.on_ground = case.kind == "honey" && case.contact;
        let mut world = World::new(&mut level, &mut ticks);
        let id = world.spawn_entity(entity);
        world.begin_entity_tick();
        world.with_listed_entity_mut(id, &mut |entity| {
            entity.delta = Vec3::new(0.125, -0.375, 0.25)
        });
        if case.kind == "lid" {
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
            if case.kind == "lid" && tick == 11 {
                world.with_block_entity::<ShulkerBoxEntity, _>(pos, |lid, _| {
                    lid.trigger_event(1, 0)
                });
            }
            world.tick_block_entities();
            let (previous, progress) = if case.kind == "lid" {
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
            let actual = [
                me.position.x.to_bits() as i64,
                me.position.y.to_bits() as i64,
                me.position.z.to_bits() as i64,
                me.delta.x.to_bits() as i64,
                me.delta.y.to_bits() as i64,
                me.delta.z.to_bits() as i64,
                i64::from(previous),
                i64::from(progress),
            ];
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
