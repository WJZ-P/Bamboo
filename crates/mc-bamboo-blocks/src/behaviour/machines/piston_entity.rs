//! `PistonMovingBlockEntity`：活塞动画期间那一格上的方块实体。
//!
//! 活塞把要移动的方块换成 `moving_piston` 并挂上这个实体，实体每刻推进半格，
//! 按移动面推动实体，到一格时把真正的方块放回去。

use std::any::Any;

use mc_bamboo_core::{Axis, BlockPos, Direction, Vec3};
use mc_bamboo_data::{BlockClass, blocks};
use mc_bamboo_nbt::Tag;

use crate::{
    Aabb,
    block_entity::BlockEntity,
    shape::{self, Boxes, CollisionContext},
    state::{BlockState, EXTENDED, FACING, SHORT, WATERLOGGED},
    world::block_push::{BlockPush, PushSource},
    world::{
        UPDATE_ALL, UPDATE_CLIENTS, UPDATE_INVISIBLE, UPDATE_KNOWN_SHAPE, UPDATE_LIMIT,
        UPDATE_MOVE_BY_PISTON, UPDATE_NEIGHBORS, UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS, World,
    },
};

/// 每刻推进的进度，官方的 `progress += 0.5F`。
const PROGRESS_PER_TICK: f32 = 0.5;
/// `SHORT` 的分界线，`1.0F - progress < 0.25F`。
const SHORT_THRESHOLD: f32 = 0.25;

/// 一次移动。
pub struct PistonMoving {
    pos: BlockPos,
    moved_state: BlockState,
    direction: Direction,
    extending: bool,
    is_source_piston: bool,
    progress: f32,
    progress_o: f32,
}

impl PistonMoving {
    /// `PistonMovingBlockEntity(worldPosition, blockState, movedState, direction, extending, isSourcePiston)`。
    ///
    /// 官方还会存 `blockState`（`moving_piston` 自己的状态），这里不读它，不存。
    pub(crate) fn new(
        pos: BlockPos,
        moved_state: BlockState,
        direction: Direction,
        extending: bool,
        is_source_piston: bool,
    ) -> Self {
        Self {
            pos,
            moved_state,
            direction,
            extending,
            is_source_piston,
            progress: 0.0,
            progress_o: 0.0,
        }
    }

    /// `getMovedState`：活塞正在搬运的方块状态。
    ///
    /// `getMovedState`: the block state being moved by this piston.
    pub const fn moved_state(&self) -> BlockState {
        self.moved_state
    }

    /// `isExtending`。
    pub(super) const fn is_extending(&self) -> bool {
        self.extending
    }

    /// `getDirection`。
    pub(super) const fn direction(&self) -> Direction {
        self.direction
    }

    /// `getProgress(a)`：上一次和这一次的进度之间插值。
    pub(super) fn progress(&self, a: f32) -> f32 {
        let factor = a.min(1.0);
        self.progress_o + factor * (self.progress - self.progress_o)
    }

    /// 录制层要看到的全部内部状态；不再含绝对时刻。
    pub fn observed_facts(&self) -> (u32, u8, bool, bool, u32, u32) {
        (
            self.moved_state.0,
            self.direction.id() as u8,
            self.extending,
            self.is_source_piston,
            self.progress.to_bits(),
            self.progress_o.to_bits(),
        )
    }

    /// 缓存重放：按录下的全部字段造回同一个实体，其余字段走 `new` 的初值后覆盖。
    pub fn from_facts(
        pos: BlockPos,
        moved_state: BlockState,
        direction: u8,
        extending: bool,
        source: bool,
        progress: u32,
        progress_o: u32,
    ) -> Self {
        Self {
            pos,
            moved_state,
            direction: Direction::from_id(i32::from(direction)),
            extending,
            is_source_piston: source,
            progress: f32::from_bits(progress),
            progress_o: f32::from_bits(progress_o),
        }
    }

    /// 算阶段拷出的只读碰撞形状：`PistonMovingBlockEntity.getCollisionShape`。
    ///
    /// 方块实体表不是 `Sync`，并行算阶段借不到整张表；视图只带这份按值拷出的形状。
    pub fn collision_shape(&self) -> Vec<crate::Aabb> {
        self.collision_boxes().into_owned()
    }

    /// 存档读入：官方写的是 `progressO`，读回时 `progress` 和 `progressO` 相等。
    pub fn set_archive_progress(&mut self, progress: f32) {
        self.progress = progress;
        self.progress_o = progress;
    }

    fn movement_direction(&self) -> Direction {
        if self.extending {
            self.direction
        } else {
            self.direction.opposite()
        }
    }

    /// `getExtendedProgress`：伸长时从 -1 走到 0，缩回时从 1 走到 0。
    fn extended_progress(&self, progress: f32) -> f32 {
        if self.extending {
            progress - 1.0
        } else {
            1.0 - progress
        }
    }

    /// `getCollisionShape`：源活塞缩回时还有一段活塞头的形状。
    pub(super) fn collision_boxes(&self) -> Boxes {
        self.collision_boxes_for(None)
    }

    /// 推实体期间，同向且还没走完的活塞只留下静止底座。
    /// During a push, unfinished pistons moving in the same direction retain only the base.
    pub fn collision_boxes_for(&self, noclip: Option<Direction>) -> Boxes {
        let mut boxes = Vec::new();
        if !self.extending
            && self.is_source_piston
            && self.moved_state.class() == BlockClass::PistonBaseBlock
        {
            let extended = self.moved_state.with(EXTENDED, true);
            boxes.extend(
                shape::collision_boxes(extended, self.pos, CollisionContext::Empty).into_owned(),
            );
        }

        if self.progress < 1.0 && noclip == Some(self.movement_direction()) {
            return std::borrow::Cow::Owned(boxes);
        }

        let short = self.extending != (1.0 - self.progress < SHORT_THRESHOLD);
        let block_state = if self.is_source_piston {
            BlockState(blocks::PISTON_HEAD)
                .with(FACING, self.direction)
                .with(SHORT, short)
        } else {
            self.moved_state
        };

        let extended = self.extended_progress(self.progress);
        let (dx, dy, dz) = self.direction.normal();
        let moved = shape::moved(
            &shape::collision_boxes(block_state, self.pos, CollisionContext::Empty),
            f64::from(dx) * f64::from(extended),
            f64::from(dy) * f64::from(extended),
            f64::from(dz) * f64::from(extended),
        );
        boxes.extend(moved);
        std::borrow::Cow::Owned(boxes)
    }

    fn push_entities(&self, world: &mut World, step: f64) {
        let travel = self.movement_direction();
        let retracting_source = !self.extending && self.is_source_piston;
        let base = (retracting_source && self.moved_state.class() == BlockClass::PistonBaseBlock)
            .then(|| self.moved_state.with(EXTENDED, true));
        let state = if base.is_some() {
            BlockState(blocks::PISTON_HEAD)
                .with(SHORT, self.progress > SHORT_THRESHOLD)
                .with(FACING, self.moved_state.get(FACING))
        } else {
            self.moved_state
        };
        let boxes = shape::collision_boxes(state, self.pos, CollisionContext::Empty);
        let offset = Vec3::new(
            f64::from(self.pos.x),
            f64::from(self.pos.y),
            f64::from(self.pos.z),
        )
        .relative(
            self.direction,
            f64::from(self.extended_progress(self.progress)),
        );
        let Some(bounds) = boxes.iter().copied().reduce(union) else {
            return;
        };
        let start = bounds.moved(offset.x, offset.y, offset.z);
        let motion = Vec3::default().relative(travel, step);
        let area = start.expanded_towards(motion.x, motion.y, motion.z);
        let source = PushSource::Piston {
            pos: self.pos,
            travel,
            base,
        };
        world.push_from_block(
            self.pos,
            travel,
            area,
            source,
            BlockPush::Sweep {
                parts: &boxes,
                offset,
                step,
                slime: self.moved_state.is(blocks::SLIME_BLOCK),
                retracting_source,
            },
        );
        if self.moved_state.is(blocks::HONEY_BLOCK) && travel.axis() != Axis::Y {
            let top = Aabb::new(0., bounds.max_y, 0., 1., 1.5000010000000001, 1.)
                .moved(offset.x, offset.y, offset.z);
            world.push_from_block(
                self.pos,
                travel,
                top,
                source,
                BlockPush::Carry {
                    top,
                    support_box: start,
                    step,
                },
            );
        }
    }

    /// `finalTick`：立刻结束这一次移动，在方块被别的操作替换之前把方块放回去。
    pub(super) fn final_tick(&mut self, world: &mut World) {
        if self.progress_o >= 1.0 {
            return;
        }
        self.progress = 1.0;
        self.progress_o = 1.0;
        world.remove_block_entity(self.pos);
        if !world.block_state(self.pos).is(blocks::MOVING_PISTON) {
            return;
        }
        let new_state = if self.is_source_piston {
            BlockState::AIR
        } else {
            world.update_from_neighbour_shapes(self.moved_state, self.pos)
        };
        world.set_block_and_update(self.pos, new_state);
        world.neighbor_changed(self.pos, new_state.block());
    }

    /// `tick`：推进半格，走完一格时把方块放回去。
    fn tick(&mut self, world: &mut World) {
        self.progress_o = self.progress;
        if self.progress_o >= 1.0 {
            world.remove_block_entity(self.pos);
            if !world.block_state(self.pos).is(blocks::MOVING_PISTON) {
                return;
            }
            let new_state = world.update_from_neighbour_shapes(self.moved_state, self.pos);
            if new_state.is_air() {
                // 340：`UPDATE_INVISIBLE | UPDATE_MOVE_BY_PISTON | UPDATE_KNOWN_SHAPE |
                // UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS`。
                world.set_block(
                    self.pos,
                    self.moved_state,
                    UPDATE_INVISIBLE
                        | UPDATE_MOVE_BY_PISTON
                        | UPDATE_KNOWN_SHAPE
                        | UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS,
                );
                world.update_or_destroy(
                    self.moved_state,
                    new_state,
                    self.pos,
                    UPDATE_ALL,
                    UPDATE_LIMIT,
                );
            } else {
                let new_state = if new_state.has(WATERLOGGED) && new_state.get(WATERLOGGED) {
                    new_state.with(WATERLOGGED, false)
                } else {
                    new_state
                };
                world.set_block(
                    self.pos,
                    new_state,
                    UPDATE_MOVE_BY_PISTON | UPDATE_CLIENTS | UPDATE_NEIGHBORS,
                );
                world.neighbor_changed(self.pos, new_state.block());
            }
            return;
        }

        let next = self.progress + PROGRESS_PER_TICK;
        self.push_entities(world, f64::from(next - self.progress));
        self.progress = next;
        if self.progress >= 1.0 {
            self.progress = 1.0;
        }
    }
}

fn union(a: Aabb, b: Aabb) -> Aabb {
    Aabb::new(
        a.min_x.min(b.min_x),
        a.min_y.min(b.min_y),
        a.min_z.min(b.min_z),
        a.max_x.max(b.max_x),
        a.max_y.max(b.max_y),
        a.max_z.max(b.max_z),
    )
}

impl BlockEntity for PistonMoving {
    fn pos(&self) -> BlockPos {
        self.pos
    }

    fn tick(&mut self, world: &mut World) {
        self.tick(world);
    }

    fn pre_remove_side_effects(&mut self, world: &mut World, _pos: BlockPos, _state: BlockState) {
        self.final_tick(world);
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
        use crate::archive::tag::{encode_block_state, put};
        let mut out = Vec::new();
        put(&mut out, "blockState", encode_block_state(self.moved_state));
        put(&mut out, "facing", Tag::Byte(self.direction.id() as i8));
        // 官方 saveAdditional 写的是 progressO，不是这一刻的 progress。
        put(&mut out, "progress", Tag::Float(self.progress_o));
        put(&mut out, "extending", Tag::Byte(i8::from(self.extending)));
        put(
            &mut out,
            "source",
            Tag::Byte(i8::from(self.is_source_piston)),
        );
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noclip_keeps_the_retracting_base_and_other_movement_directions() {
        let pos = BlockPos::new(0, 64, 0);
        let state = BlockState(blocks::PISTON).with(FACING, Direction::East);
        let mut moving = PistonMoving::new(pos, state, Direction::East, false, true);
        let base = shape::collision_boxes(state.with(EXTENDED, true), pos, CollisionContext::Empty);
        assert_eq!(moving.collision_boxes_for(Some(Direction::West)), base);
        assert_eq!(
            moving.collision_boxes_for(Some(Direction::East)),
            moving.collision_boxes()
        );
        assert_ne!(moving.collision_boxes(), base);
        moving.set_archive_progress(1.0);
        assert_eq!(
            moving.collision_boxes_for(Some(Direction::West)),
            moving.collision_boxes()
        );
    }
}
