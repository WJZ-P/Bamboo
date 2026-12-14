//! `PistonBaseBlock`、`PistonHeadBlock`、`MovingPistonBlock`。
//!
//! 活塞要信号才动：`checkIfExtend` 只发方块事件，事件在下一刻由 `runBlockEvents` 执行，
//! 这时才真的推方块。要移动的方块换成 `moving_piston` 加一个方块实体，两刻后放回原处，
//! 见 [`piston_entity`](super::piston_entity)。实体由移动方块实体在推进动画时推动。
//! 伸出和收回的音效在 `triggerEvent` 里发出去，音调用的就是官方从世界随机源取的那一个数。

mod delete_after_move;

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, PushReaction, blocks, sounds::sound_event};

use self::delete_after_move::DeleteAfterMove;
use super::{
    facing_the_view, piston_entity::PistonMoving, piston_structure::PistonStructureResolver,
};
use crate::{
    behaviour::{Behaviour, Plain},
    context::{Actor, PlaceContext, UseContext},
    interact::InteractionResult,
    shape::Boxes,
    state::{BlockState, EXTENDED, FACING, PISTON_TYPE, PistonType},
    world::{
        UPDATE_CLIENTS, UPDATE_INVISIBLE, UPDATE_KNOWN_SHAPE, UPDATE_LIMIT, UPDATE_MOVE_BY_PISTON,
        UPDATE_NEIGHBORS, UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS, World,
    },
};

/// `PistonBaseBlock`。
pub(super) struct PistonBase;

impl Behaviour for PistonBase {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        _world: &World,
    ) -> Option<BlockState> {
        Some(facing_the_view(block, ctx).with(EXTENDED, false))
    }

    /// 放下时如果已经通电，立刻准备伸出。
    fn set_placed_by(&self, state: BlockState, world: &mut World, pos: BlockPos, _placer: &Actor) {
        check_if_extend(world, pos, state);
    }

    fn neighbor_changed(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _source: &'static Block,
    ) {
        check_if_extend(world, pos, state);
    }

    /// `onPlace`：换成活塞时检查，指令放的已经有了方块实体就不检查。
    fn on_place(&self, state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
        if !old.is_same_block(state) && !world.has_block_entity(pos) {
            check_if_extend(world, pos, state);
        }
    }

    /// `triggerEvent`：伸出、收回真的在这里发生。
    fn trigger_event(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        param_a: i32,
        param_b: i32,
    ) -> bool {
        let direction = state.get(FACING);
        let extended_state = state.with(EXTENDED, true);
        let extend = get_neighbor_signal(world, pos, direction);
        if extend && (param_a == 1 || param_a == 2) {
            world.set_block(pos, extended_state, UPDATE_CLIENTS);
            return false;
        }
        if !extend && param_a == 0 {
            return false;
        }

        match param_a {
            0 => {
                if !move_blocks(world, pos, direction, true, is_sticky(state)) {
                    return false;
                }
                world.set_block(pos, extended_state, EXTENDED_FLAGS);
                // `playSound(null, pos, PISTON_EXTEND, BLOCKS, 0.5, nextFloat * 0.25 + 0.6)`。
                // 分开乘加，对齐 Java `nextFloat() * 0.25F + 0.6F`，不用融合乘加。
                world.play_piston_sound(
                    pos,
                    sound_event("minecraft:block.piston.extend"),
                    0.5,
                    0.25,
                    0.6,
                );
                // `level.gameEvent(BLOCK_ACTIVATE, pos, Context.of(extendedState))`。
                world.game_event(
                    crate::game_event::GameEvent::BlockActivate,
                    crate::world::block_center_public(pos),
                    crate::game_event::dispatch::EventContext::for_state(extended_state),
                );
            }
            1 | 2 => {
                world.with_block_entity::<PistonMoving, _>(
                    pos.relative(direction),
                    |entity, world| {
                        entity.final_tick(world);
                    },
                );

                let sticky = is_sticky(state);
                let moving_state = moving_piston_state(direction, sticky);
                world.set_block(pos, moving_state, RETRACT_FLAGS);
                world.set_block_entity(Box::new(PistonMoving::new(
                    pos,
                    state
                        .default_state()
                        .with(FACING, Direction::from_id(param_b & 7)),
                    direction,
                    false,
                    true,
                )));
                world.update_neighbors_at(pos, moving_state.block());
                world.update_neighbour_shapes(moving_state, pos, UPDATE_CLIENTS, UPDATE_LIMIT);
                if sticky {
                    retract_sticky_piston(world, pos, direction, param_a);
                } else {
                    world.remove_block(pos.relative(direction));
                }
                // `playSound(null, pos, PISTON_CONTRACT, BLOCKS, 0.5, nextFloat * 0.15 + 0.6)`。
                world.play_piston_sound(
                    pos,
                    sound_event("minecraft:block.piston.contract"),
                    0.5,
                    0.15,
                    0.6,
                );
                // `level.gameEvent(BLOCK_DEACTIVATE, pos, Context.of(movingPistonState))`。
                world.game_event(
                    crate::game_event::GameEvent::BlockDeactivate,
                    crate::world::block_center_public(pos),
                    crate::game_event::dispatch::EventContext::for_state(moving_state),
                );
            }
            _ => {}
        }
        true
    }
}

/// 方块换成 `moving_piston` 用的 324：可见性、移动方块、不跑方块实体的移除副作用。
const MOVING_FLAGS: u32 =
    UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS | UPDATE_MOVE_BY_PISTON | UPDATE_INVISIBLE;
/// 收回时写活塞自己那一格、以及清掉旧活塞头用的 276。
const RETRACT_FLAGS: u32 =
    UPDATE_SKIP_BLOCK_ENTITY_SIDEEFFECTS | UPDATE_KNOWN_SHAPE | UPDATE_INVISIBLE;
/// 伸出时写活塞自己的 67：更新邻居和客户端，算作被活塞移动。
const EXTENDED_FLAGS: u32 = UPDATE_NEIGHBORS | UPDATE_CLIENTS | UPDATE_MOVE_BY_PISTON;
/// 打掉 `Popped` 方块用的 18：通知客户端，跳过形状更新。
const POPPED_FLAGS: u32 = UPDATE_CLIENTS | UPDATE_KNOWN_SHAPE;
/// 原来要推的方块最后剩下的格子写成空气用的 82。
const LEFTOVER_FLAGS: u32 = UPDATE_CLIENTS | UPDATE_KNOWN_SHAPE | UPDATE_MOVE_BY_PISTON;

/// 这个状态是粘性活塞。
fn is_sticky(state: BlockState) -> bool {
    state.is(blocks::STICKY_PISTON)
}

/// 粘性活塞收回时，两格外的移动方块或者被粘回来的方块。
fn retract_sticky_piston(world: &mut World, pos: BlockPos, direction: Direction, param_a: i32) {
    let two_pos = pos.relative_by(direction, 2);
    let moving_state = world.block_state(two_pos);
    let piston_piece = moving_state.is(blocks::MOVING_PISTON)
        && world
            .block_entity::<PistonMoving>(two_pos)
            .is_some_and(|entity| entity.direction() == direction && entity.is_extending());
    if piston_piece {
        world.with_block_entity::<PistonMoving, _>(two_pos, |entity, world| {
            entity.final_tick(world);
        });
        return;
    }

    let can_pull = param_a == 1
        && !moving_state.is_air()
        && is_pushable(
            moving_state,
            world,
            two_pos,
            direction.opposite(),
            false,
            direction,
        )
        && (moving_state.push_reaction() == PushReaction::PushPull
            || moving_state.is(blocks::PISTON)
            || moving_state.is(blocks::STICKY_PISTON));
    if can_pull {
        move_blocks(world, pos, direction, false, true);
    } else {
        world.remove_block(pos.relative(direction));
    }
}

/// `checkIfExtend`：通电且没伸出就发伸出的方块事件，断电且伸出了就发收回的事件。
fn check_if_extend(world: &mut World, pos: BlockPos, state: BlockState) {
    let direction = state.get(FACING);
    let extend = get_neighbor_signal(world, pos, direction);
    if extend && !state.get(EXTENDED) {
        if PistonStructureResolver::new(pos, direction, true).resolve(world) {
            world.block_event(pos, state.block(), 0, direction.id());
        }
    } else if !extend && state.get(EXTENDED) {
        let pushed_pos = pos.relative_by(direction, 2);
        let pushed_state = world.block_state(pushed_pos);
        let mut event = 1;
        if pushed_state.is(blocks::MOVING_PISTON) && pushed_state.get(FACING) == direction {
            let moving = world.block_entity::<PistonMoving>(pushed_pos);
            if moving.is_some_and(|entity| {
                entity.is_extending()
                    && (entity.progress(0.0) < 0.5
                        || world.entity_ticked_this_tick(pushed_pos)
                        || world.is_handling_tick())
            }) {
                event = 2;
            }
        }
        world.block_event(pos, state.block(), event, direction.id());
    }
}

/// `getNeighborSignal`：活塞方向和下面那一格不看，上面六格都要看。
fn get_neighbor_signal(world: &World, pos: BlockPos, push_direction: Direction) -> bool {
    for direction in Direction::ALL {
        if direction != push_direction && world.has_signal(pos.relative(direction), direction) {
            return true;
        }
    }
    if world.has_signal(pos, Direction::Down) {
        return true;
    }
    let above = pos.above();
    for direction in Direction::ALL {
        if direction != Direction::Down && world.has_signal(above.relative(direction), direction) {
            return true;
        }
    }
    false
}

/// `PistonBaseBlock.isPushable`：这一格的方块能不能被活塞带着走。
///
/// `allow_destroyable` 是推的一方能不能把 `Popped` 的方块打掉，`connection_direction` 是
/// 指定方块面的方向，`PushReaction.PUSH` 的方块只有面朝它时才跟着走。
pub(super) fn is_pushable(
    state: BlockState,
    world: &World,
    pos: BlockPos,
    direction: Direction,
    allow_destroyable: bool,
    connection_direction: Direction,
) -> bool {
    if !world.is_inside_build_height(pos.y) || !world.is_within_world_border(pos) {
        return false;
    }
    if state.is_air() {
        return true;
    }
    if direction == Direction::Down && pos.y == world.min_y() {
        return false;
    }
    if direction == Direction::Up && pos.y == world.max_y() {
        return false;
    }
    if !state.is(blocks::PISTON) && !state.is(blocks::STICKY_PISTON) {
        if state.is_unbreakable() {
            return false;
        }
        match state.push_reaction() {
            PushReaction::Immoveable => return false,
            PushReaction::Popped => return allow_destroyable,
            PushReaction::Push => return direction == connection_direction,
            PushReaction::PushPull | PushReaction::IgnoreEntity => {}
        }
    } else if state.get(EXTENDED) {
        return false;
    }
    !state.has_block_entity()
}

/// `moveBlocks`：把结构里的方块换成移动方块，收回时还要先清掉活塞头。
fn move_blocks(
    world: &mut World,
    piston_pos: BlockPos,
    direction: Direction,
    extending: bool,
    sticky: bool,
) -> bool {
    let arm_pos = piston_pos.relative(direction);
    if !extending && world.block_state(arm_pos).is(blocks::PISTON_HEAD) {
        world.set_block(arm_pos, BlockState::AIR, RETRACT_FLAGS);
    }

    let mut resolver = PistonStructureResolver::new(piston_pos, direction, extending);
    if !resolver.resolve(world) {
        return false;
    }
    let to_push = resolver.to_push().to_vec();
    let to_destroy = resolver.to_destroy().to_vec();
    let push_direction = resolver.push_direction();
    // 世界方块事件：拒绝时当作解析失败，伸出的活塞不动，往回拉的粘性活塞不带方块。
    // World block event: a veto acts like a failed resolve.
    if world.watches(crate::block_hooks::PISTON)
        && world.vetoes(crate::block_hooks::BlockChange::Piston {
            pos: piston_pos,
            direction,
            extending,
            moved: &to_push,
            destroyed: &to_destroy,
        })
    {
        return false;
    }

    // 官方先用 `deleteAfterMove` 记下这些格子原来的样子，换完方块后剩下的写成空气。
    // 遍历顺序是 `HashMap` 的桶顺序，见 [`DeleteAfterMove`]。
    let mut delete_after_move = DeleteAfterMove::default();
    let mut to_push_shapes = Vec::with_capacity(to_push.len());
    for &pos in &to_push {
        let state = world.block_state(pos);
        delete_after_move.put(pos, state);
        to_push_shapes.push(state);
    }

    let mut to_update = Vec::with_capacity(to_push.len() + to_destroy.len());

    // `Popped` 的方块先打掉：`dropResources` 在换成空气之前，方块实体还在，
    // 潜影盒的战利品表读得到里面的东西。破坏事件 2001 官方只在客户端发。
    //
    // `Popped` blocks go first: `dropResources` runs before the air write while the block entity
    // is still there, so a shulker box's loot table can read its contents. Vanilla only plays
    // the 2001 break event on the client.
    for &pos in to_destroy.iter().rev() {
        let state = world.block_state(pos);
        world.drop_resources(state, pos);
        world.set_block(pos, BlockState::AIR, POPPED_FLAGS);
        world.game_event(
            crate::game_event::GameEvent::BlockDestroy,
            crate::world::block_center_public(pos),
            crate::game_event::dispatch::EventContext::for_state(state),
        );
        to_update.push(state);
    }

    for i in (0..to_push.len()).rev() {
        let pos = to_push[i];
        let block_state = world.block_state(pos);
        let moved = pos.relative(push_direction);
        delete_after_move.remove(moved);
        // 被推的方块只记朝向，`TYPE` 留在默认的 normal，官方的 `moveBlocks` 就是这样。
        let actual = BlockState(blocks::MOVING_PISTON).with(FACING, direction);
        world.set_block(moved, actual, MOVING_FLAGS);
        world.set_block_entity(Box::new(PistonMoving::new(
            moved,
            to_push_shapes[i],
            direction,
            extending,
            false,
        )));
        to_update.push(block_state);
    }

    if extending {
        let piston_type = if sticky {
            PistonType::Sticky
        } else {
            PistonType::Normal
        };
        let head = BlockState(blocks::PISTON_HEAD)
            .with(FACING, direction)
            .with(PISTON_TYPE, piston_type);
        let moving = moving_piston_state(direction, sticky);
        delete_after_move.remove(arm_pos);
        world.set_block(arm_pos, moving, MOVING_FLAGS);
        world.set_block_entity(Box::new(PistonMoving::new(
            arm_pos, head, direction, true, true,
        )));
    }

    let air = BlockState::AIR;
    for (pos, _) in delete_after_move.iter() {
        world.set_block(pos, air, LEFTOVER_FLAGS);
    }
    for (pos, old_state) in delete_after_move.iter() {
        old_state.update_indirect_neighbour_shapes(world, pos, UPDATE_CLIENTS, UPDATE_LIMIT);
        world.update_neighbour_shapes(air, pos, UPDATE_CLIENTS, UPDATE_LIMIT);
        air.update_indirect_neighbour_shapes(world, pos, UPDATE_CLIENTS, UPDATE_LIMIT);
    }

    let mut update_index = 0;
    for &pos in to_destroy.iter().rev() {
        let state = to_update[update_index];
        update_index += 1;
        state.affect_neighbors_after_removal(world, pos);
        state.update_indirect_neighbour_shapes(world, pos, UPDATE_CLIENTS, UPDATE_LIMIT);
        world.update_neighbors_at(pos, state.block());
    }
    for &pos in to_push.iter().rev() {
        let state = to_update[update_index];
        update_index += 1;
        world.update_neighbors_at(pos, state.block());
    }
    if extending {
        world.update_neighbors_at(arm_pos, BlockState(blocks::PISTON_HEAD).block());
    }
    true
}

/// `MovingPistonBlock` 的默认状态加上朝向和类型。收回时活塞自己那一格和活塞头用这个。
fn moving_piston_state(direction: Direction, sticky: bool) -> BlockState {
    let piston_type = if sticky {
        PistonType::Sticky
    } else {
        PistonType::Normal
    };
    BlockState(blocks::MOVING_PISTON)
        .with(FACING, direction)
        .with(PISTON_TYPE, piston_type)
}

/// `PistonHeadBlock`。
pub(super) struct PistonHead;

/// 活塞头背后的那一格。
fn base_pos(arm: BlockState, pos: BlockPos) -> BlockPos {
    pos.relative(arm.get(FACING).opposite())
}

/// `isFittingBase`。
fn is_fitting_base(arm: BlockState, base: BlockState) -> bool {
    let base_block = if arm.get(PISTON_TYPE) == PistonType::Normal {
        blocks::PISTON
    } else {
        blocks::STICKY_PISTON
    };
    base.is(base_block) && base.get(EXTENDED) && base.get(FACING) == arm.get(FACING)
}

impl Behaviour for PistonHead {
    fn can_survive(&self, state: BlockState, world: &World, pos: BlockPos) -> bool {
        let base = world.block_state(base_pos(state, pos));
        is_fitting_base(state, base)
            || base.is(blocks::MOVING_PISTON) && base.get(FACING) == state.get(FACING)
    }

    fn update_shape(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        direction: Direction,
        neighbor_pos: BlockPos,
        neighbor: BlockState,
    ) -> BlockState {
        if direction.opposite() == state.get(FACING) && !state.can_survive(world, pos) {
            return BlockState::AIR;
        }
        Plain.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn affect_neighbors_after_removal(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        let base = base_pos(state, pos);
        if is_fitting_base(state, world.block_state(base)) {
            world.destroy_block(base, true, UPDATE_LIMIT);
        }
    }

    fn neighbor_changed(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        source: &'static Block,
    ) {
        if state.can_survive(world, pos) {
            world.neighbor_changed(base_pos(state, pos), source);
        }
    }

    /// 官方只在玩家不掉落方块（创造模式的 `preventsBlockDrops`）时在这里拆底座，
    /// 生存模式改由 [`PistonHead::affect_neighbors_after_removal`] 拆。
    fn player_will_destroy(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        player: &Actor,
    ) -> BlockState {
        if player.prevents_block_drops {
            let base = base_pos(state, pos);
            if is_fitting_base(state, world.block_state(base)) {
                world.destroy_block(base, false, UPDATE_LIMIT);
            }
        }
        Plain.player_will_destroy(state, world, pos, player)
    }
}

/// `MovingPistonBlock`。方块实体还在时右键不吃点击，动画结束后那一格才会被拿走。
pub(super) struct MovingPiston;

impl Behaviour for MovingPiston {
    /// 没有方块实体的移动方块是残留，右键清掉它。
    fn use_without_item(
        &self,
        _state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if world.has_block_entity(ctx.clicked_pos()) {
            return InteractionResult::Pass;
        }
        world.remove_block(ctx.clicked_pos());
        InteractionResult::Consume
    }

    /// `destroy`：活塞头外面那一格换成空气时，把背后的活塞底座一起拿掉。
    fn destroy(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        let relative = pos.relative(state.get(FACING).opposite());
        let base = world.block_state(relative);
        if (base.is(blocks::PISTON) || base.is(blocks::STICKY_PISTON)) && base.get(EXTENDED) {
            world.remove_block(relative);
        }
    }

    /// `getCollisionShape`：形状在方块实体里，跟着动画走。
    fn collision_boxes(
        &self,
        _state: BlockState,
        world: &World,
        pos: BlockPos,
        _context: crate::shape::CollisionContext,
    ) -> Boxes {
        match world.block_entity::<PistonMoving>(pos) {
            Some(entity) => entity.collision_boxes(),
            None => std::borrow::Cow::Owned(Vec::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::items;

    use super::*;
    use crate::{
        BlockTicks,
        testing::{TestLevel, actor_holding},
    };

    const BASE: BlockPos = BlockPos::new(0, 64, 0);
    const HEAD: BlockPos = BlockPos::new(0, 65, 0);

    /// 朝上伸出的活塞和它的活塞头。
    fn extended_piston() -> TestLevel {
        let mut level = TestLevel::new();
        let base = BlockState(blocks::PISTON)
            .with(FACING, Direction::Up)
            .with(EXTENDED, true);
        let head = BlockState(blocks::PISTON_HEAD)
            .with(FACING, Direction::Up)
            .with(PISTON_TYPE, PistonType::Normal);
        level.set(BASE, base);
        level.set(HEAD, head);
        level
    }

    fn break_head(level: &mut TestLevel, prevents_block_drops: bool) {
        let mut actor = actor_holding(items::AIR);
        actor.prevents_block_drops = prevents_block_drops;
        crate::destroy_block(level, &mut BlockTicks::new(), &actor, HEAD);
    }

    /// 朝下的粘性活塞开始缩回时，压在底座上的中继器留着：底座这时是 `moving_piston`，
    /// 形状来自方块实体，刚开始缩回时还是伸出的底座，顶面是整的。以前按状态查表，形状是空的，
    /// 中继器被形状更新打掉了（oracle 种子 77001 第 116246 题）。
    #[test]
    fn a_repeater_on_a_retracting_piston_stays() {
        let mut level = TestLevel::new();
        let base = BlockState(blocks::STICKY_PISTON)
            .with(FACING, Direction::Down)
            .with(EXTENDED, true);
        let head = BlockState(blocks::PISTON_HEAD)
            .with(FACING, Direction::Down)
            .with(PISTON_TYPE, PistonType::Sticky);
        let top = BASE.above();
        level.set(BASE, base);
        level.set(BASE.below(), head);
        level.set(top, BlockState(blocks::REPEATER));

        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.block_event(BASE, base.block(), 1, Direction::Down.id());
        world.run_block_events();

        assert!(level.get(BASE).is(blocks::MOVING_PISTON));
        assert!(level.get(top).is(blocks::REPEATER));
    }

    /// 活塞推走充能铁轨时，铁轨原来那一格不通知下面那一格的邻居：官方
    /// `BaseRailBlock.affectNeighborsAfterRemoval` 在 `movedByPiston` 为真时什么都不做。
    /// 铁轨下面那块石头旁边有一盏状态过期的灯（亮着但没有信号），它不该被这次推动更新到。
    ///
    /// A piston pushing a powered rail does not update the neighbours of the block below the
    /// rail's old spot: vanilla `BaseRailBlock.affectNeighborsAfterRemoval` does nothing when
    /// `movedByPiston` is set. A stale lamp (lit, no signal) beside the stone under the rail
    /// must not hear about the push.
    #[test]
    fn a_rail_pushed_by_a_piston_does_not_update_around_its_old_spot() {
        let mut level = TestLevel::new();
        let base = BlockState(blocks::PISTON).with(FACING, Direction::East);
        let rail = BASE.relative(Direction::East);
        let lamp = rail.below().relative(Direction::South);
        let stale_lamp = BlockState(blocks::REDSTONE_LAMP).with(crate::state::LIT, true);
        level.set(BASE, base);
        level.set(BASE.above(), BlockState(blocks::REDSTONE_BLOCK));
        level.set(rail.below(), BlockState(blocks::STONE));
        level.set(rail, BlockState(blocks::POWERED_RAIL));
        level.set(lamp, stale_lamp);

        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.block_event(BASE, base.block(), 0, Direction::East.id());
        world.run_block_events();
        assert!(world.block_state(rail).is(blocks::MOVING_PISTON));
        assert!(world.block_state(BASE).get(EXTENDED));

        assert!(!ticks.has_scheduled_tick(lamp, stale_lamp.block_id()));
    }

    /// 取一次音调之后世界随机源的内部种子。
    fn seed_after_one_pitch(level: &TestLevel) -> i64 {
        let random = level.random.clone();
        random.source().next_float();
        random.source().seed()
    }

    /// 伸出和收回的音效还没做，但官方从世界随机源取一次音调。少取这一次，
    /// 后面所有随机数都会错开（oracle 种子 20261109 第 170043 题的火计划刻）。
    #[test]
    fn the_extend_event_takes_the_sound_pitch_from_the_level_random() {
        let mut level = TestLevel::new();
        let base = BlockState(blocks::PISTON).with(FACING, Direction::Up);
        level.set(BASE, base);
        level.set(BASE.below(), BlockState(blocks::REDSTONE_BLOCK));
        let expected = seed_after_one_pitch(&level);

        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.block_event(BASE, base.block(), 0, 0);
        world.run_block_events();

        assert!(world.block_state(BASE).get(EXTENDED));
        assert_eq!(world.random().seed(), expected);
    }

    #[test]
    fn the_retract_event_takes_the_sound_pitch_from_the_level_random() {
        let mut level = extended_piston();
        let base = level.get(BASE);
        let expected = seed_after_one_pitch(&level);

        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.block_event(BASE, base.block(), 1, 0);
        world.run_block_events();

        assert!(world.block_state(BASE).is(blocks::MOVING_PISTON));
        assert_eq!(world.random().seed(), expected);
    }

    /// 创造模式在 `player_will_destroy` 里先拆底座，生存模式留到头被移除时的形状更新。
    /// 写方块的先后能看出走的是哪条路，最后底座都没了。
    #[test]
    fn creative_players_break_the_base_first() {
        let mut creative = extended_piston();
        break_head(&mut creative, true);
        assert_eq!(creative.writes[0].0, BASE);
        assert_eq!(creative.get(BASE), BlockState::AIR);

        let mut survival = extended_piston();
        break_head(&mut survival, false);
        assert_eq!(survival.writes[0].0, HEAD);
        assert_eq!(survival.get(BASE), BlockState::AIR);
    }
}
