//! `BellBlock`。

use mc_bamboo_core::{Axis, BlockPos, Direction};
use mc_bamboo_data::{Block, sounds::sound_event};

use crate::{
    behaviour::{
        Behaviour, Plain,
        common::{FaceAttached, can_support_center, default_state},
    },
    context::{PlaceContext, UseContext},
    interact::InteractionResult,
    state::{BELL_ATTACHMENT, BellAttachType, BlockState, HORIZONTAL_FACING, POWERED, SupportType},
    world::World,
};

/// 点在钟的这个高度以上时敲不响，那里是挂钟的横梁。
const MAX_RING_HEIGHT: f32 = 0.8124;

/// `BellBlock`。敲钟的动画和声音都在方块实体里，这里只决定敲不敲得响。
pub(super) struct Bell;

/// `getConnectedDirection`：钟朝外的那个方向，支撑在它的反方向。
fn connected_direction(state: BlockState) -> Direction {
    match state.get(BELL_ATTACHMENT) {
        BellAttachType::Floor => Direction::Up,
        BellAttachType::Ceiling => Direction::Down,
        BellAttachType::SingleWall | BellAttachType::DoubleWall => {
            state.get(HORIZONTAL_FACING).opposite()
        }
    }
}

/// `isProperHit`：钟的侧面才敲得响，挂法决定了是哪两面。
pub(crate) fn is_proper_hit(state: BlockState, clicked: Direction, click_y: f64) -> bool {
    if clicked.axis() == Axis::Y || click_y > f64::from(MAX_RING_HEIGHT) {
        return false;
    }
    let along_facing = state.get(HORIZONTAL_FACING).axis() == clicked.axis();
    match state.get(BELL_ATTACHMENT) {
        BellAttachType::Floor => along_facing,
        BellAttachType::SingleWall | BellAttachType::DoubleWall => !along_facing,
        BellAttachType::Ceiling => true,
    }
}

/// 谁敲的钟：`attemptToRing` 的 `entity`，`BLOCK_CHANGE` 的源。
///
/// Who rang the bell: `attemptToRing`'s `entity`, the source of `BLOCK_CHANGE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Ringer {
    pub entity: Option<crate::entity::EntityUid>,
    pub player: bool,
}

/// `attemptToRing(entity, level, pos, direction)` / `BellBlockEntity.updateEntities`：
/// `BellBlockEntity.onHit` 排方块事件（1，方向；没给方向时用钟的朝向），敲钟发声，通知 32 格内
/// 活着的带大脑生物写 `HEARD_BELL_TIME`，最后以敲钟者为源发 `BLOCK_CHANGE`。
///
/// `attemptToRing(entity, level, pos, direction)` / `BellBlockEntity.updateEntities`:
/// `BellBlockEntity.onHit` queues block event (1, direction; the bell's facing when none is
/// given), plays the sound, sets `HEARD_BELL_TIME` on alive brained mobs within 32 blocks,
/// then posts `BLOCK_CHANGE` with the ringer as source.
pub fn ring(world: &mut World, pos: BlockPos, direction: Option<Direction>, ringer: Ringer) {
    let state = world.block_state(pos);
    // `be instanceof BellBlockEntity`：这一格已经不是钟时什么都不做。
    // `be instanceof BellBlockEntity`: nothing happens once this cell is no longer a bell.
    if !state.is(mc_bamboo_data::blocks::BELL) {
        return;
    }
    let direction = direction.unwrap_or_else(|| state.get(HORIZONTAL_FACING));
    // 世界方块事件拒绝时钟不响：不排方块事件、不出声、不惊动村民、不发游戏事件。
    // A veto leaves the bell silent: no block event, sound, villager alert or game event.
    if world.vetoes_bell(ringer.entity, pos, direction) {
        return;
    }
    world.block_event(pos, state.block(), 1, direction.id());
    world.play_block_sound(pos, sound_event("minecraft:block.bell.use"), 2.0, 1.0);
    let now = world.game_time();
    let area = mc_bamboo_core::Aabb::new(
        f64::from(pos.x) - 48.0,
        f64::from(pos.y) - 48.0,
        f64::from(pos.z) - 48.0,
        f64::from(pos.x + 1) + 48.0,
        f64::from(pos.y + 1) + 48.0,
        f64::from(pos.z + 1) + 48.0,
    );
    let cx = f64::from(pos.x) + 0.5;
    let cy = f64::from(pos.y) + 0.5;
    let cz = f64::from(pos.z) + 0.5;
    let mut targets = Vec::new();
    world.level().for_each_entity_in(area, &mut |public| {
        if !public.removed
            && let crate::entity::KindPublic::Mob(mob) = &public.kind
            && mob.is_alive()
        {
            let dx = cx - public.position.x;
            let dy = cy - public.position.y;
            let dz = cz - public.position.z;
            if dx * dx + dy * dy + dz * dz < 32.0 * 32.0 {
                targets.push(public.uid);
            }
        }
    });
    for uid in targets {
        world.with_entity_mut(uid, &mut |entity| {
            entity.with_mob(|_, mob| {
                if let Some(brain) = mob.brain.as_mut() {
                    brain.memories.set(
                        crate::entity::mob::brain::memory::MemoryType::HeardBellTime,
                        crate::entity::mob::brain::memory::MemoryValue::Long(now),
                    );
                }
            });
        });
    }
    world.game_event(
        crate::game_event::GameEvent::BlockChange,
        crate::world::block_center_public(pos),
        crate::game_event::dispatch::EventContext {
            source_entity: ringer.entity,
            source_player: ringer.entity.filter(|_| ringer.player),
            ..Default::default()
        },
    );
}

/// 点在顶面或者底面：立在地上或者挂在天花板上。
fn floor_or_ceiling_state(
    default: BlockState,
    ctx: &PlaceContext,
    world: &World,
) -> Option<BlockState> {
    let attachment = if ctx.clicked_face() == Direction::Down {
        BellAttachType::Ceiling
    } else {
        BellAttachType::Floor
    };
    let state = default
        .with(BELL_ATTACHMENT, attachment)
        .with(HORIZONTAL_FACING, ctx.horizontal_direction());
    state.can_survive(world, ctx.clicked_pos()).then_some(state)
}

/// 这条轴上两边都是完整的面。
fn has_walls_on_both_sides(world: &World, pos: BlockPos, axis: Axis) -> bool {
    let sturdy = |side: Direction| {
        world.is_face_sturdy(pos.relative(side), side.opposite(), SupportType::Full)
    };
    sturdy(axis.negative()) && sturdy(axis.positive())
}

/// 点在侧面：挂在墙上，挂不住时退回地上或者天花板，朝向不变。
fn wall_state(default: BlockState, ctx: &PlaceContext, world: &World) -> Option<BlockState> {
    let pos = ctx.clicked_pos();
    let face = ctx.clicked_face();
    let attachment = if has_walls_on_both_sides(world, pos, face.axis()) {
        BellAttachType::DoubleWall
    } else {
        BellAttachType::SingleWall
    };
    let state = default
        .with(HORIZONTAL_FACING, face.opposite())
        .with(BELL_ATTACHMENT, attachment);
    if state.can_survive(world, pos) {
        return Some(state);
    }
    let attachment = if world.is_face_sturdy(pos.below(), Direction::Up, SupportType::Full) {
        BellAttachType::Floor
    } else {
        BellAttachType::Ceiling
    };
    let state = state.with(BELL_ATTACHMENT, attachment);
    state.can_survive(world, pos).then_some(state)
}

/// `updateShape` 里挂在两面墙之间的钟和单面墙上的钟互相转换的部分。
///
/// 这里看的是传进来的邻居，不是世界里的；邻居是 `moving_piston` 时形状来自它的方块实体。
fn wall_shape_change(
    state: BlockState,
    world: &World,
    direction: Direction,
    neighbor_pos: BlockPos,
    neighbor: BlockState,
) -> Option<BlockState> {
    let sturdy = |face| world.is_state_face_sturdy(neighbor, neighbor_pos, face, SupportType::Full);
    let attachment = state.get(BELL_ATTACHMENT);
    let facing = state.get(HORIZONTAL_FACING);
    if direction.axis() != facing.axis() {
        return None;
    }
    if attachment == BellAttachType::DoubleWall && !sturdy(direction) {
        let single = state
            .with(BELL_ATTACHMENT, BellAttachType::SingleWall)
            .with(HORIZONTAL_FACING, direction.opposite());
        return Some(single);
    }
    let behind = connected_direction(state);
    if attachment == BellAttachType::SingleWall && behind == direction && sturdy(facing) {
        return Some(state.with(BELL_ATTACHMENT, BellAttachType::DoubleWall));
    }
    None
}

impl Behaviour for Bell {
    fn state_for_placement(
        &self,
        block: &'static Block,
        ctx: &PlaceContext,
        world: &World,
    ) -> Option<BlockState> {
        if ctx.clicked_face().axis() == Axis::Y {
            floor_or_ceiling_state(default_state(block), ctx, world)
        } else {
            wall_state(default_state(block), ctx, world)
        }
    }

    fn can_survive(&self, state: BlockState, world: &World, pos: BlockPos) -> bool {
        let support = connected_direction(state).opposite();
        if support == Direction::Up {
            can_support_center(world, pos.above(), Direction::Down)
        } else {
            FaceAttached::can_attach(world, pos, support)
        }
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
        let support = connected_direction(state).opposite();
        if support == direction
            && !state.can_survive(world, pos)
            && state.get(BELL_ATTACHMENT) != BellAttachType::DoubleWall
        {
            return BlockState::AIR;
        }
        wall_shape_change(state, world, direction, neighbor_pos, neighbor).unwrap_or_else(|| {
            Plain.update_shape(state, world, pos, direction, neighbor_pos, neighbor)
        })
    }

    fn neighbor_changed(
        &self,
        state: BlockState,
        world: &mut World,
        pos: BlockPos,
        _source: &'static Block,
    ) {
        let signal = world.has_neighbor_signal(pos);
        if signal != state.get(POWERED) {
            if signal {
                // 官方先敲钟再改状态。
                ring(world, pos, None, Ringer::default());
            }
            world.set_block_and_update(pos, state.with(POWERED, signal));
        }
    }

    /// `BellBlockEntity.triggerEvent`：事件 1 是摇晃，只改客户端动画。
    ///
    /// `BellBlockEntity.triggerEvent`: event 1 is the swing, a client animation only.
    fn trigger_event(
        &self,
        _state: BlockState,
        _world: &mut World,
        _pos: BlockPos,
        param_a: i32,
        _param_b: i32,
    ) -> bool {
        param_a == 1
    }

    fn use_without_item(
        &self,
        state: BlockState,
        world: &mut World,
        ctx: &UseContext,
    ) -> InteractionResult {
        let click_y = ctx.click_location().y - f64::from(ctx.clicked_pos().y);
        if is_proper_hit(state, ctx.clicked_face(), click_y) {
            ring(
                world,
                ctx.clicked_pos(),
                Some(ctx.clicked_face()),
                Ringer {
                    entity: Some(ctx.actor.uid),
                    player: true,
                },
            );
            InteractionResult::Success
        } else {
            InteractionResult::Pass
        }
    }
}
