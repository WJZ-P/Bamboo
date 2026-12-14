//! `TripWireBlock`。
//!
//! 线放下和拿走时要告诉两头的钩子，钩子再改整条线的 `attached`。实体碰到线走
//! `entityInside`（见 [`crate::behaviour::entity_inside`]），按下之后靠计划刻复查线上还有没有实体。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::{Block, items};

use crate::{
    behaviour::{
        Behaviour, Plain,
        attached::tripwire_hook::{WIRE_DIST_MAX, WireSource, calculate_state},
        common::{default_state, field_block, pipe_property},
        entity_inside::{InsideEntity, count_entities},
    },
    context::{Actor, PlaceContext},
    game_event::{GameEvent, dispatch::EventContext},
    shape::{self, Aabb},
    state::{BlockState, DISARMED, HORIZONTAL_FACING, POWERED},
    world::{UPDATE_NONE, World},
};

/// `RECHECK_PERIOD`：线被踩下后隔这么多刻复查一次。
const RECHECK_PERIOD: i32 = 10;

/// `TripWireBlock`。
pub(super) struct TripWire;

/// `shouldConnectTo`：连另一段线，或者朝着这边的钩子。
fn should_connect_to(wire: BlockState, neighbor: BlockState, direction: Direction) -> bool {
    let hook = field_block(wire.block(), "hook");
    if neighbor.is(hook.default_state) {
        neighbor.get(HORIZONTAL_FACING) == direction.opposite()
    } else {
        neighbor.is_same_block(wire)
    }
}

/// `updateSource`：往南和往西找到这段线的钩子，它们再管另一头。
fn update_source(state: BlockState, world: &mut World, pos: BlockPos) {
    let hook = field_block(state.block(), "hook");
    for direction in [Direction::South, Direction::West] {
        for distance in 1..WIRE_DIST_MAX {
            let test_pos = pos.relative_by(direction, distance);
            let block = world.block_state(test_pos);
            if block.is(hook.default_state) {
                if block.get(HORIZONTAL_FACING) == direction.opposite() {
                    let source = WireSource { distance, state };
                    calculate_state(world, test_pos, block, false, true, Some(source));
                }
                break;
            }
            if !block.is_same_block(state) {
                break;
            }
        }
    }
}

/// `state.getShape(level, pos).bounds().move(pos)`：连上时是 `column(16, 1, 2.5)`，
/// 没连上时是 `column(16, 0, 8)`，都是一个盒子。
fn shape_bounds(state: BlockState, pos: BlockPos) -> Aabb {
    let boxes = shape::outline_boxes(state, pos);
    let mut parts = boxes.iter().copied();
    let first = parts
        .next()
        .unwrap_or(Aabb::new(0.0, 0.0, 0.0, 0.0, 0.0, 0.0));
    parts
        .fold(first, |bounds, part| {
            Aabb::new(
                bounds.min_x.min(part.min_x),
                bounds.min_y.min(part.min_y),
                bounds.min_z.min(part.min_z),
                bounds.max_x.max(part.max_x),
                bounds.max_y.max(part.max_y),
                bounds.max_z.max(part.max_z),
            )
        })
        .at(pos)
}

/// `checkPressed(level, pos, entities)`。`pressed` 是列表里有没有不忽略方块触发的实体。
fn check_pressed_with(world: &mut World, pos: BlockPos, pressed: bool) {
    let mut state = world.block_state(pos);
    let was_pressed = state.get(POWERED);
    if pressed != was_pressed {
        state = state.with(POWERED, pressed);
        world.set_block_and_update(pos, state);
        update_source(state, world, pos);
    }
    if pressed {
        world.schedule_tick(pos, state.block(), RECHECK_PERIOD);
    } else if was_pressed {
        // 26.3 弹起时再排一个 1 刻的计划刻，这一刻里 `entityInside` 不会再踩下去。
        world.schedule_tick(pos, state.block(), 1);
    }
}

/// `checkPressed(level, pos)`：计划刻复查，数线的形状里所有不是旁观者的实体。
fn check_pressed(world: &mut World, pos: BlockPos) {
    let state = world.block_state(pos);
    let area = shape_bounds(state, pos);
    let pressed = count_entities(world, area, None, |entity, _| !entity.ignores_triggers) > 0;
    check_pressed_with(world, pos, pressed);
}

/// `entityInside`：没按下、也没排着计划刻时，只看碰到的这一个实体。
pub(crate) fn entity_inside(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    entity: &InsideEntity,
) {
    if state.get(POWERED) || world.has_scheduled_tick(pos, state.block()) {
        return;
    }
    use crate::block_hooks::{BlockChange, TRIGGER};
    if world.watches(TRIGGER)
        && !entity.ignores_triggers
        && world.vetoes(BlockChange::Trigger {
            entity: entity.uid,
            pos,
            state,
        })
    {
        return;
    }
    check_pressed_with(world, pos, !entity.ignores_triggers);
}

impl Behaviour for TripWire {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        let pos = ctx.clicked_pos();
        let wire = default_state(block);
        let mut state = wire;
        for direction in Direction::HORIZONTAL {
            let neighbor = world.block_state(pos.relative(direction));
            state = state.with(
                pipe_property(direction),
                should_connect_to(wire, neighbor, direction),
            );
        }
        Some(state)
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
        if direction.axis().is_horizontal() {
            return state.with(
                pipe_property(direction),
                should_connect_to(state, neighbor, direction),
            );
        }
        Plain.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn on_place(&self, state: BlockState, world: &mut World, pos: BlockPos, old: BlockState) {
        if !old.is_same_block(state) {
            update_source(state, world, pos);
        }
    }

    fn affect_neighbors_after_removal(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        update_source(state.with(POWERED, true), world, pos);
    }

    /// 用剪刀剪线时不触发钩子，线要先变成解除状态，再发 `SHEAR` 游戏事件。
    fn player_will_destroy(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        player: &Actor,
    ) -> BlockState {
        if player.main_hand == items::SHEARS {
            world.set_block(pos, state.with(DISARMED, true), UPDATE_NONE);
            world.game_event(
                GameEvent::Shear,
                crate::world::block_center_public(pos),
                EventContext {
                    sneaking: player.secondary_use,
                    source_player: Some(player.uid),
                    source_entity: Some(player.uid),
                    ..Default::default()
                },
            );
        }
        Plain.player_will_destroy(state, world, pos, player)
    }

    /// 计划刻：重读这一格，还按着才复查。
    fn tick(&self, _state: BlockState, world: &mut World, pos: BlockPos) {
        if world.block_state(pos).try_get(POWERED) == Some(true) {
            check_pressed(world, pos);
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{
        BlockTicks, destroy_block,
        state::ATTACHED,
        testing::{TestLevel, actor_holding, break_block, top_hit, use_item},
    };

    const WEST_HOOK: BlockPos = BlockPos::new(0, 64, 0);
    const EAST_HOOK: BlockPos = BlockPos::new(3, 64, 0);
    const WIRES: [BlockPos; 2] = [BlockPos::new(1, 64, 0), BlockPos::new(2, 64, 0)];

    /// 两个钩子面对面，最后一根线还没放。
    fn line_missing_a_wire() -> TestLevel {
        let mut level = TestLevel::new();
        let stone = BlockState(blocks::STONE);
        level.set(WEST_HOOK.west(), stone);
        level.set(EAST_HOOK.east(), stone);
        level.set(WIRES[1].below(), stone);
        let hook = BlockState(blocks::TRIPWIRE_HOOK);
        level.set(WEST_HOOK, hook.with(HORIZONTAL_FACING, Direction::East));
        level.set(EAST_HOOK, hook.with(HORIZONTAL_FACING, Direction::West));
        level.set(WIRES[0], BlockState(blocks::TRIPWIRE));
        level
    }

    fn finished_line() -> TestLevel {
        let mut level = line_missing_a_wire();
        let actor = actor_holding(items::STRING);
        use_item(&mut level, &actor, top_hit(WIRES[1].below()));
        level
    }

    #[test]
    fn the_last_wire_attaches_the_whole_line() {
        let level = finished_line();
        for pos in [WEST_HOOK, EAST_HOOK, WIRES[0], WIRES[1]] {
            assert!(level.get(pos).get(ATTACHED), "{pos:?}");
        }
    }

    /// 线被徒手弄断时钩子先触发，隔一会儿钩子自己的刻才断开。
    #[test]
    fn breaking_a_wire_by_hand_fires_the_hooks() {
        let mut level = finished_line();
        break_block(&mut level, WIRES[0]);
        assert!(level.get(WIRES[0]).is_air());
        for hook in [WEST_HOOK, EAST_HOOK] {
            assert!(level.get(hook).get(ATTACHED), "{hook:?}");
            assert!(level.get(hook).get(POWERED), "{hook:?}");
        }
    }

    #[test]
    fn shears_cut_the_line_without_firing_it() {
        let mut level = finished_line();
        let actor = actor_holding(items::SHEARS);
        destroy_block(&mut level, &mut BlockTicks::new(), &actor, WIRES[0]);
        assert!(level.get(WIRES[0]).is_air());
        for hook in [WEST_HOOK, EAST_HOOK] {
            assert!(!level.get(hook).get(ATTACHED), "{hook:?}");
            assert!(!level.get(hook).get(POWERED), "{hook:?}");
        }
        assert!(!level.get(WIRES[1]).get(ATTACHED));
    }

    fn pig_on(pos: BlockPos) -> crate::entity::Entity {
        let mut pig = crate::entity::Entity::by_mob_type(
            crate::entity::mob::MobType::Pig,
            mc_bamboo_core::Vec3::new(f64::from(pos.x) + 0.5, f64::from(pos.y), 0.5),
        );
        if let Some(mob) = pig.kind.mob_mut() {
            mob.no_ai = true;
        }
        pig
    }

    /// 猪走上线：线和两头的钩子一起按下，线排 10 刻复查；猪走了以后复查松开，再排 1 刻。
    #[test]
    fn a_mob_on_the_wire_fires_both_hooks_until_the_recheck_finds_it_gone() {
        let mut level = finished_line();
        level.set(WIRES[0].below(), BlockState(blocks::STONE));
        let mut ticks = BlockTicks::new();
        {
            let mut world = crate::World::new(&mut level, &mut ticks);
            world.spawn_entity(pig_on(WIRES[0]));
            world.tick_entities();
        }
        assert!(level.get(WIRES[0]).get(POWERED));
        assert!(!level.get(WIRES[1]).get(POWERED));
        for hook in [WEST_HOOK, EAST_HOOK] {
            assert!(level.get(hook).get(POWERED), "{hook:?}");
        }
        let wire = BlockState(blocks::TRIPWIRE).block_id();
        assert!(ticks.has_scheduled_tick(WIRES[0], wire));

        for id in level.entities().ids() {
            level.entities_mut_for_test().remove(id);
        }
        crate::run_scheduled_ticks(&mut level, &mut ticks, 10);
        assert!(!level.get(WIRES[0]).get(POWERED));
        assert!(ticks.has_scheduled_tick(WIRES[0], wire));
        // 钩子跟着弹起（线复查时通知过它们，它们自己的复查也到期了）。
        for now in 11..=20 {
            crate::run_scheduled_ticks(&mut level, &mut ticks, now);
        }
        for hook in [WEST_HOOK, EAST_HOOK] {
            assert!(!level.get(hook).get(POWERED), "{hook:?}");
        }
    }

    /// 剪刀剪线：线先变成 `disarmed`，再发 `SHEAR` 游戏事件。
    #[test]
    fn trigger_veto_leaves_the_wire_and_both_hooks_idle() {
        use crate::block_hooks::{
            TRIGGER,
            tests::{listen, seen},
        };
        let mut level = finished_line();
        level.set(WIRES[0].below(), BlockState(blocks::STONE));
        let sink = listen(&mut level, TRIGGER, None);
        let mut ticks = BlockTicks::new();
        {
            let mut world = crate::World::new(&mut level, &mut ticks);
            world.spawn_entity(pig_on(WIRES[0]));
            world.tick_entities();
        }
        assert_eq!(seen(&sink), [TRIGGER]);
        for p in [WIRES[0], WEST_HOOK, EAST_HOOK] {
            assert!(!level.get(p).get(POWERED));
        }
    }

    #[test]
    fn shears_disarm_the_wire_before_it_is_removed() {
        let mut level = finished_line();
        let state = level.get(WIRES[0]);
        let mut ticks = BlockTicks::new();
        let mut world = crate::World::new(&mut level, &mut ticks);
        let returned = TripWire.player_will_destroy(
            state,
            &mut world,
            WIRES[0],
            &actor_holding(items::SHEARS),
        );
        assert_eq!(returned, state);
        assert!(world.block_state(WIRES[0]).get(DISARMED));
    }

    /// 只有朝着这段线的钩子才算数。
    #[test]
    fn a_hook_facing_away_stays_out_of_it() {
        let mut level = line_missing_a_wire();
        let hook = level.get(WEST_HOOK);
        level.set(WEST_HOOK, hook.with(HORIZONTAL_FACING, Direction::North));
        let actor = actor_holding(items::STRING);
        use_item(&mut level, &actor, top_hit(WIRES[1].below()));
        assert!(!level.get(EAST_HOOK).get(ATTACHED));
        assert!(!level.get(WIRES[0]).get(ATTACHED));
    }
}
