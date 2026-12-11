//! `Block.fallOn` 的伤害参数和落地时的方块变化。
//! Damage parameters and block changes from `Block.fallOn`.

use mc_bamboo_core::{Aabb, BlockPos, Direction, Vec3};
use mc_bamboo_data::{BlockAncestor, blocks};

use crate::{
    BlockState, World,
    game_event::{GameEvent, dispatch::EventContext},
    state::{SPELEOTHEM_THICKNESS, SpeleothemThickness, VERTICAL_DIRECTION},
    world::block_center_public,
};

use super::{
    Entity, EntityUid,
    ctx::{Command, EntityCtx},
    mob::DamageKind,
};

/// 脚下用于求支撑方块的薄层。 / The slice below the feet used to find the supporting block.
#[inline]
pub fn support_slice(bounds: Aabb) -> Aabb {
    Aabb {
        min_y: bounds.min_y - 1.0e-6,
        max_y: bounds.min_y,
        ..bounds
    }
}

/// 方块传给 `Entity.causeFallDamage` 的参数。返回 `None` 时方块不调用伤害入口。
/// Parameters passed by the block to `Entity.causeFallDamage`. `None` skips the call.
pub fn fall_damage(
    state: BlockState,
    distance: f64,
    suppresses_bounce: bool,
) -> Option<(f64, f32, DamageKind)> {
    if state.is(blocks::SLIME_BLOCK) {
        return (!suppresses_bounce).then_some((distance, 0.0, DamageKind::Fall));
    }
    if state.is_a(BlockAncestor::PowderSnowBlock) {
        return None;
    }
    if state.is(blocks::HAY_BLOCK) || state.is(blocks::HONEY_BLOCK) {
        return Some((distance, 0.2, DamageKind::Fall));
    }
    if state.is(blocks::POINTED_DRIPSTONE)
        && state.get(VERTICAL_DIRECTION) == Direction::Up
        && state.get(SPELEOTHEM_THICKNESS) == SpeleothemThickness::Tip
    {
        return Some((distance + 2.5, 2.0, DamageKind::Stalagmite));
    }
    // `Blocks` 给床和架状蘑菇注册的 `fallDistanceReduction` 都是 0.5F。
    // `Blocks` registers a fall distance reduction of 0.5F for beds and shelf mushrooms.
    let reduction = if state.is_a(BlockAncestor::BedBlock) || state.is(blocks::SHELF_MUSHROOM) {
        0.5_f32
    } else {
        0.0
    };
    Some((distance * f64::from(1.0 - reduction), 1.0, DamageKind::Fall))
}

/// `FarmlandBlock.fallOn` 的体积门限，用 float 运算。
/// The volume threshold in `FarmlandBlock.fallOn`, with float arithmetic.
pub fn can_trample_farmland(width: f32, height: f32) -> bool {
    width * width * height > 0.512_f32
}

/// `FarmlandBlock.turnToBaseBlock`，移动中的生物可能暂时脱离实体表。
/// `FarmlandBlock.turnToBaseBlock`; the moving mob may be detached from the entity table.
pub fn turn_farmland_to_dirt(
    world: &mut World<'_>,
    pos: BlockPos,
    mut context: EventContext,
    detached: Option<&mut Entity>,
) {
    let state = world.block_state(pos);
    if !state.is(blocks::FARMLAND) {
        return;
    }
    let dirt = BlockState(blocks::DIRT);
    world.push_entities_up_with_detached(pos, state, dirt, detached);
    world.set_block_and_update(pos, dirt);
    context.affected_state = Some(dirt);
    world.game_event(GameEvent::BlockChange, block_center_public(pos), context);
}

/// `TurtleEggBlock.destroyEgg` 的随机数和方块更新。调用方检查实体是否有权限踩蛋。
/// 取完随机数后问世界方块事件，拒绝时蛋不少。
///
/// Random draw and block update in `TurtleEggBlock.destroyEgg`. The caller checks
/// eligibility; the world block event comes after the draw.
pub fn trample_turtle_egg(world: &mut World<'_>, by: EntityUid, pos: BlockPos, chance: i32) {
    let state = world.block_state(pos);
    if state.is(blocks::TURTLE_EGG) && chance > 0 && world.random().next_int(chance) == 0 {
        let eggs = state.get(crate::state::EGGS);
        let proposed = if eggs <= 1 {
            world.fluid_state(pos).legacy_block()
        } else {
            state.with(crate::state::EGGS, eggs - 1)
        };
        if !world.vetoes_entity_change(by, pos, proposed) {
            crate::behaviour::misc::turtle_egg::decrease_eggs(world, pos, state);
        }
    }
}

/// 落地粒子取脚下方块。只有实体中心越过方块边界时才把粒子位置收回到边缘。
/// Landing particles use the supporting block and move to its edge when the entity overhangs.
pub fn fall_particles(
    position: Vec3,
    pos: BlockPos,
    state: BlockState,
    power: f64,
) -> Option<(Vec3, i32)> {
    let power = mc_bamboo_core::mth::floor(power);
    if power <= 0 || state.is_air() {
        return None;
    }
    let mut at = position;
    let feet = BlockPos::containing(position);
    if feet.x != pos.x || feet.z != pos.z {
        let x = position.x - f64::from(pos.x) - 0.5;
        let z = position.z - f64::from(pos.z) - 0.5;
        let max = x.abs().max(z.abs());
        at.x = f64::from(pos.x) + 0.5 + x / max * 0.5;
        at.z = f64::from(pos.z) + 0.5 + z / max * 0.5;
    }
    let spread = (f64::from(0.2_f32) + f64::from(power) / 15.0).min(2.5);
    Some((at, (150.0 * spread) as i32))
}

/// 落地音色取实体中心下方 0.2 格处的方块。
/// The fall sound samples the block 0.2 blocks below the entity's feet.
pub fn fall_sound_pos(position: Vec3) -> BlockPos {
    BlockPos::containing(Vec3::new(
        position.x,
        position.y - f64::from(0.2_f32),
        position.z,
    ))
}

/// `Entity.getOnPosLegacy` 的零点二格偏移，优先取支撑方块的 X/Z。
/// The 0.2-block offset in `Entity.getOnPosLegacy`, using the support block's X/Z.
pub fn on_pos_legacy(
    position: Vec3,
    supporting: Option<BlockPos>,
    block_at: impl FnOnce(BlockPos) -> BlockState,
) -> BlockPos {
    use mc_bamboo_data::tags::block_tags;

    let below = fall_sound_pos(position);
    let Some(main) = supporting else {
        return below;
    };
    let state = block_at(main);
    if state.is_tagged(block_tags::FENCES)
        || state.is_tagged(block_tags::WALLS)
        || state.is_a(BlockAncestor::FenceGateBlock)
    {
        main
    } else {
        BlockPos::new(main.x, below.y, main.z)
    }
}

/// 方块落地效果之后，按当前支撑方块发出振动。
/// Emit the vibration using the support state after the block's landing effects.
pub(crate) fn hit_ground(me: &mut Entity, ctx: &mut dyn EntityCtx, fallback: BlockState) {
    ctx.emit(
        Command::HitGround {
            supporting: me.main_supporting_block,
            fallback,
        },
        me,
    );
}

/// `Block.bounceOn` 及其后的游戏事件与位置同步。
/// `Block.bounceOn` followed by its game event and position sync.
pub(crate) fn bounce(
    me: &mut Entity,
    ctx: &mut dyn EntityCtx,
    state: BlockState,
    plays_shelf_sound: bool,
) {
    if plays_shelf_sound && state.is(blocks::SHELF_MUSHROOM) {
        let pos = me.on_pos(ctx.blocks(), 0.500001);
        ctx.emit(
            Command::MobBlockSound {
                pos,
                sound: "minecraft:block.shelf_mushroom.bounce",
                source: mc_bamboo_data::sounds::BLOCKS,
                volume: 1.0,
                pitch: 1.0,
            },
            me,
        );
    }
    ctx.emit(
        Command::GameEvent {
            event: GameEvent::Bounce,
            position: me.position,
            context: EventContext {
                source_entity: Some(me.id),
                ..Default::default()
            },
        },
        me,
    );
    me.sync_position = true;
}
