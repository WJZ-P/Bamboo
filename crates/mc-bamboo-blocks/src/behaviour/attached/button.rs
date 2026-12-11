//! `ButtonBlock`。

use mc_bamboo_core::{BlockPos, Direction};
use mc_bamboo_data::Block;

use super::{attached_direct_signal, attached_own_signal, update_attached_neighbours};
use crate::{
    behaviour::{
        Behaviour,
        common::{FaceAttached, field_bool, field_int, field_sound},
        entity_inside::InsideEntity,
    },
    context::{PlaceContext, UseContext},
    entity::{EntityUid, KindPublic},
    game_event::{GameEvent, dispatch::EventContext},
    interact::InteractionResult,
    shape::Aabb,
    state::{BlockState, POWERED},
    world::World,
};

/// `BlockSetType.canButtonBeActivatedByArrows()`：木头一类的按钮。
///
/// `BlockSetType.canButtonBeActivatedByArrows()`: wooden kinds of button.
fn activated_by_arrows(block: &Block) -> bool {
    field_bool(block, "type.canButtonBeActivatedByArrows")
}

/// `ButtonBlock.entityInside`：能被箭按下、还没按下的按钮跑一次 `checkPressed`。
///
/// `ButtonBlock.entityInside`: an arrow-pressable button that is not pressed runs
/// `checkPressed`.
pub(crate) fn entity_inside(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    entity: &InsideEntity,
) {
    if !activated_by_arrows(state.block()) || state.get(POWERED) {
        return;
    }
    check_pressed(state, world, pos, Some(entity));
}

/// `ButtonBlock.checkPressed`：选中框 `getShape(...).bounds()` 里有没有箭（`AbstractArrow`）。
/// 和当前状态不一致就改 `powered`、更新邻居、放按下 / 弹起声、发 `BLOCK_ACTIVATE` /
/// `BLOCK_DEACTIVATE`（源是找到的第一支箭）；按着的话再排 `ticksToStayPressed` 刻后复查。
/// `ticking` 是这一刻正在走 `entityInside` 的实体，它暂时不在实体表里。
///
/// `ButtonBlock.checkPressed`: is there an arrow (`AbstractArrow`) inside the outline's
/// bounds? When that differs from the state, flip `powered`, update neighbours, play the
/// click and post `BLOCK_ACTIVATE` / `BLOCK_DEACTIVATE` (sourced by the first arrow found);
/// while pressed, re-check `ticksToStayPressed` ticks later. `ticking` is the entity running
/// `entityInside` this tick, which is out of the entity table for now.
fn check_pressed(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    ticking: Option<&InsideEntity>,
) {
    let block = state.block();
    let arrow = if activated_by_arrows(block) {
        first_arrow(world, state, pos, ticking)
    } else {
        None
    };
    let pressed = arrow.is_some();
    if pressed != state.get(POWERED) {
        world.set_block_and_update(pos, state.with(POWERED, pressed));
        update_attached_neighbours(state, world, pos);
        let sound = if pressed {
            "type.buttonClickOn"
        } else {
            "type.buttonClickOff"
        };
        world.play_block_sound(pos, field_sound(block, sound), 1.0, 1.0);
        let event = if pressed {
            GameEvent::BlockActivate
        } else {
            GameEvent::BlockDeactivate
        };
        world.game_event(
            event,
            crate::world::block_center_public(pos),
            EventContext {
                source_entity: arrow,
                ..EventContext::default()
            },
        );
    }
    if pressed {
        world.schedule_tick(pos, block, field_int(block, "ticksToStayPressed"));
    }
}

/// `getEntitiesOfClass(AbstractArrow, shape.bounds().move(pos)).findFirst()`：先查实体表（跳过
/// 正在 tick 的那一个），再看正在 tick 的那一个。
///
/// `getEntitiesOfClass(AbstractArrow, ...).findFirst()`: the entity table first (skipping the
/// ticking one), then the ticking one.
fn first_arrow(
    world: &World,
    state: BlockState,
    pos: BlockPos,
    ticking: Option<&InsideEntity>,
) -> Option<EntityUid> {
    // `outline_boxes` 给的是格内坐标，`bounds().move(pos)` 要挪到世界坐标。
    // `outline_boxes` is cell-local; `bounds().move(pos)` moves it into world space.
    let (dx, dy, dz) = (f64::from(pos.x), f64::from(pos.y), f64::from(pos.z));
    let boxes: Vec<Aabb> = crate::shape::outline_boxes(state, pos)
        .iter()
        .map(|part| {
            Aabb::new(
                part.min_x + dx,
                part.min_y + dy,
                part.min_z + dz,
                part.max_x + dx,
                part.max_y + dy,
                part.max_z + dz,
            )
        })
        .collect();
    let mut area: Option<Aabb> = None;
    for part in &boxes {
        area = Some(area.map_or(*part, |area| {
            Aabb::new(
                area.min_x.min(part.min_x),
                area.min_y.min(part.min_y),
                area.min_z.min(part.min_z),
                area.max_x.max(part.max_x),
                area.max_y.max(part.max_y),
                area.max_z.max(part.max_z),
            )
        }));
    }
    let area = area?;
    let skip = ticking.map(|entity| entity.uid);
    let mut found = None;
    world.level().for_each_entity_in(area, &mut |public| {
        if found.is_none()
            && Some(public.uid) != skip
            && !public.removed
            && matches!(public.kind, KindPublic::Arrow(_))
            && public.bounding_box().intersects(area)
        {
            found = Some(public.uid);
        }
    });
    found.or_else(|| {
        ticking
            .filter(|entity| entity.arrow && entity.bounds.intersects(area))
            .map(|entity| entity.uid)
    })
}

/// `ButtonBlock.press(state, level, pos, player)`：置 `powered=true`、更新自己和附着方块周围、
/// 排按压时长计划刻、放按下音效（有玩家时排除本人）、发 `BLOCK_ACTIVATE`。
///
/// `ButtonBlock.press(state, level, pos, player)`: set `powered=true`, update neighbours
/// around the button and its support, schedule the release tick, play the click-on sound
/// (excluding the pressing player when present) and post `BLOCK_ACTIVATE`.
pub(crate) fn press(
    state: BlockState,
    world: &mut World,
    pos: BlockPos,
    player: Option<EntityUid>,
) {
    let block = state.block();
    world.set_block_and_update(pos, state.with(POWERED, true));
    update_attached_neighbours(state, world, pos);
    world.schedule_tick(pos, block, field_int(block, "ticksToStayPressed"));
    let sound = field_sound(block, "type.buttonClickOn");
    if player.is_some() {
        world.play_block_sound_except(pos, sound, 1.0, 1.0);
    } else {
        world.play_block_sound(pos, sound, 1.0, 1.0);
    }
    world.game_event(
        GameEvent::BlockActivate,
        crate::world::block_center_public(pos),
        EventContext {
            source_player: player,
            source_entity: player,
            ..EventContext::default()
        },
    );
}

/// `ButtonBlock`。
pub(super) struct Button;

impl Behaviour for Button {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        FaceAttached.state_for_placement(block, ctx, world)
    }

    fn can_survive(&self, state: BlockState, world: &World, pos: BlockPos) -> bool {
        FaceAttached.can_survive(state, world, pos)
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
        FaceAttached.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
    }

    fn affect_neighbors_after_removal(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if state.get(POWERED) {
            update_attached_neighbours(state, world, pos);
        }
    }

    fn use_without_item(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        if state.get(POWERED) {
            return InteractionResult::Consume;
        }
        press(state, world, ctx.clicked_pos(), Some(ctx.actor.uid));
        InteractionResult::Success
    }

    /// `ButtonBlock.tick`：按着时 `checkPressed`，木按钮上还插着箭就继续按着。
    ///
    /// `ButtonBlock.tick`: while pressed run `checkPressed`; a wooden button with an arrow
    /// still in it stays pressed.
    fn tick(&self, state: BlockState, world: &mut World, pos: BlockPos) {
        if state.get(POWERED) {
            check_pressed(state, world, pos, None);
        }
    }

    fn own_signal(&self, state: BlockState, _world: &World, _pos: BlockPos) -> i32 {
        attached_own_signal(state)
    }

    fn direct_signal(
        &self,
        state: BlockState,
        _world: &World,
        _pos: BlockPos,
        direction: Direction,
    ) -> i32 {
        attached_direct_signal(state, direction)
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{blocks, sounds::sound_event};

    use super::*;
    use crate::{
        BlockTicks, Effect, entity::Entity, interact::run_scheduled_ticks, testing::TestLevel,
    };

    const BUTTON: BlockPos = BlockPos::new(0, 64, 0);

    /// 按钮选中框（世界坐标）的中心，箭就放在这里。
    ///
    /// The centre of the button's outline in world space, where the arrow goes.
    fn centre(state: BlockState) -> Vec3 {
        let part = crate::shape::outline_boxes(state, BUTTON)[0];
        Vec3::new(
            (part.min_x + part.max_x) / 2.0 + f64::from(BUTTON.x),
            (part.min_y + part.max_y) / 2.0 + f64::from(BUTTON.y),
            (part.min_z + part.max_z) / 2.0 + f64::from(BUTTON.z),
        )
    }

    fn inside(state: BlockState, arrow: bool) -> InsideEntity {
        let c = centre(state);
        InsideEntity {
            uid: 77,
            bounds: Aabb::new(
                c.x - 0.25,
                c.y - 0.25,
                c.z - 0.25,
                c.x + 0.25,
                c.y + 0.25,
                c.z + 0.25,
            ),
            y: c.y - 0.25,
            on_ground: false,
            living: !arrow,
            ignores_triggers: false,
            arrow,
            falling_block: false,
            boat: false,
            context: EventContext::default(),
        }
    }

    fn clicks(effects: &[Effect]) -> Vec<i32> {
        effects
            .iter()
            .filter_map(|effect| match effect {
                Effect::Sound { sound, .. } => Some(*sound),
                _ => None,
            })
            .collect()
    }

    /// 官方 `ButtonBlock.entityInside` → `checkPressed`：箭碰到木按钮就按下、排 30 刻的复查；
    /// 别的实体、石按钮都不行。
    ///
    /// Official `ButtonBlock.entityInside` → `checkPressed`: an arrow presses a wooden button
    /// and schedules the 30-tick re-check; other entities and stone buttons do nothing.
    #[test]
    fn an_arrow_presses_a_wooden_button_but_not_a_stone_one() {
        let oak = BlockState(blocks::OAK_BUTTON);
        for (state, arrow, pressed) in [
            (oak, true, true),
            (oak, false, false),
            (BlockState(blocks::STONE_BUTTON), true, false),
        ] {
            let mut level = TestLevel::new();
            level.set(BUTTON, state);
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            crate::behaviour::entity_inside::entity_inside(
                &mut world,
                BUTTON,
                state,
                &inside(state, arrow),
            );
            let effects = world.into_effects();
            assert_eq!(level.get(BUTTON).get(POWERED), pressed);
            let expected: Vec<i32> = if pressed {
                vec![i32::from(sound_event(
                    "minecraft:block.wooden_button.click_on",
                ))]
            } else {
                Vec::new()
            };
            assert_eq!(clicks(&effects), expected);
            assert_eq!(ticks.has_scheduled_tick(BUTTON, state.block_id()), pressed);
        }
    }

    /// 计划刻复查时箭还在就继续按着；箭没了才弹起。
    ///
    /// The scheduled re-check keeps the button pressed while the arrow stays and releases it
    /// once the arrow is gone.
    #[test]
    fn a_pressed_wooden_button_stays_down_while_the_arrow_is_in_it() {
        let state = BlockState(blocks::OAK_BUTTON);
        let mut level = TestLevel::new();
        level.set(BUTTON, state.with(POWERED, true));
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.schedule_tick(BUTTON, state.block(), 30);
            let mut arrow = Entity::arrow(centre(state));
            arrow.delta = Vec3::default();
            world.spawn_entity(arrow);
            let _ = world.into_effects();
        }
        run_scheduled_ticks(&mut level, &mut ticks, 30);
        assert!(level.get(BUTTON).get(POWERED));
        assert!(ticks.has_scheduled_tick(BUTTON, state.block_id()));
        for id in level.entities().ids() {
            level.entities_mut_for_test().remove(id);
        }
        let outcome = run_scheduled_ticks(&mut level, &mut ticks, 60);
        assert!(!level.get(BUTTON).get(POWERED));
        assert_eq!(
            clicks(&outcome.effects),
            [i32::from(sound_event(
                "minecraft:block.wooden_button.click_off"
            ))]
        );
    }
}

#[cfg(test)]
mod flight_tests {
    use mc_bamboo_core::{BlockPos, Direction, Vec3};
    use mc_bamboo_data::blocks;

    use crate::{
        BlockState, BlockTicks,
        entity::{Entity, EntityKind},
        state::{ATTACH_FACE, AttachFace, HORIZONTAL_FACING, POWERED},
        testing::TestLevel,
        world::World,
    };

    /// 一支箭飞过木按钮那一格、插进后面的墙：按钮被按下。
    ///
    /// An arrow flying through a wooden button's cell into the wall behind presses it.
    #[test]
    fn an_arrow_stuck_in_the_wall_behind_presses_the_button() {
        let button = BlockPos::new(1, 64, 0);
        let mut level = TestLevel::new();
        level.set(BlockPos::new(2, 64, 0), BlockState(blocks::STONE));
        level.set(
            button,
            BlockState(blocks::OAK_BUTTON)
                .with(ATTACH_FACE, AttachFace::Wall)
                .with(HORIZONTAL_FACING, Direction::West),
        );
        let mut ticks = BlockTicks::default();
        let mut world = World::new(&mut level, &mut ticks);
        let mut arrow = Entity::arrow(Vec3::new(0.5, 64.5, 0.5));
        arrow.delta = Vec3::new(1.0, 0.0, 0.0);
        let id = world.spawn_entity(arrow);
        world.tick_entities();
        assert!(!world.block_state(button).get(POWERED));
        world.tick_entities();
        assert!(matches!(
            world.entity(id).map(|entity| entity.kind),
            Some(EntityKind::Arrow(arrow)) if arrow.in_ground
        ));
        assert!(world.block_state(button).get(POWERED));
    }
}
