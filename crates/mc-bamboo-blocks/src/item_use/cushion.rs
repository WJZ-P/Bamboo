//! 坐垫物品的 `useOn`：官方 `CushionItem.useOn`。
//!
//! 只能点方块顶面；炼药锅、漏斗、堆肥桶这些（`#cushion_uses_collision_shape`）先按碰撞
//! 形状重新算一次点到的位置，坐垫才坐在形状里面而不是外形框上。位置是放置格中心、点击点的
//! 高度；站得住（`Cushion.canBePlacedAt`）且那里没有别的坐垫才放，朝向取整到玩家朝着的水平面。
//!
//! `CushionItem.useOn`. Only the top face works; cauldrons, hoppers and composters
//! (`#cushion_uses_collision_shape`) first re-aim the click against the collision
//! shape. The cushion goes to the placement cell's centre at the click height,
//! only when `Cushion.canBePlacedAt` holds and no other cushion is there, facing
//! the player's nearest horizontal direction.

use mc_bamboo_core::{Direction, Vec3};
use mc_bamboo_data::{registries::data_component_type, sounds, tags::block_tags};
use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, defaults};

use crate::{
    CollisionContext,
    context::{BlockHit, PlaceContext, UseContext},
    entity::{Entity, EntityKind, cushion, hanging::stack_custom_name},
    game_event::{GameEvent, dispatch::EventContext},
    interact::InteractionResult,
    item_exchange::ItemExchange,
    world::World,
};

/// `CushionItem.COLLISION_SHAPE_RAYCAST_EPSILON`。
const RAYCAST_EPSILON: f64 = 0.001;

/// `CushionItem.recalculateContextForSpecialCollisionShapes`：点中的是
/// `#cushion_uses_collision_shape` 方块时，从眼睛沿视线穿过点击点再走 0.001，
/// 对它的碰撞形状重新求交；求不到就沿用原来的点击。
///
/// `CushionItem.recalculateContextForSpecialCollisionShapes`: for a
/// `#cushion_uses_collision_shape` block, clip from the eye through the click
/// point plus 0.001 against its collision shape; keep the click when it misses.
fn special_collision_hit(world: &World, ctx: &UseContext) -> BlockHit {
    let pos = ctx.clicked_pos();
    let state = world.block_state(pos);
    if !state.is_tagged(block_tags::CUSHION_USES_COLLISION_SHAPE) {
        return ctx.hit;
    }
    let actor = ctx.actor;
    let eye = Vec3::new(
        actor.position.x,
        actor.position.y + actor.eye_height,
        actor.position.z,
    );
    let click = ctx.click_location();
    let along = click.subtract(eye).normalize();
    let end = click.add(along.scale(RAYCAST_EPSILON));
    let shape = crate::shape::collision_boxes(state, pos, CollisionContext::Empty);
    crate::shape::clip(&shape, eye, end, pos).unwrap_or(ctx.hit)
}

/// `CushionItem.useOn`。
pub(super) fn use_on(world: &mut World, ctx: &UseContext) -> InteractionResult {
    let hit = special_collision_hit(world, ctx);
    if hit.face != Direction::Up {
        return InteractionResult::Fail;
    }
    let recalculated = UseContext { hit, ..*ctx };
    let pos = PlaceContext::new(recalculated, world).clicked_pos();
    // `Vec3.atCenterOfWithY(clickedPos, clickLocation.y)`。
    let position = Vec3::new(
        f64::from(pos.x) + 0.5,
        hit.location.y,
        f64::from(pos.z) + 0.5,
    );
    let bounds = cushion::bounding_box(position);
    if !cushion::can_be_placed_at(&*world, bounds) {
        return InteractionResult::Fail;
    }
    // `getEntitiesOfClass(Cushion.class, aabb)`：那里已经有坐垫就放不下。
    // `getEntitiesOfClass(Cushion.class, aabb)`: an existing cushion blocks it.
    let occupied = world.level().entities_table().iter_public().any(|public| {
        !public.removed
            && matches!(public.kind, crate::entity::KindPublic::Cushion(_))
            && public.bounding_box().intersects(bounds)
    });
    if occupied {
        return InteractionResult::Fail;
    }
    // `EntityType.create(createDefaultStackConfig(...))`：物品的自定义名和 `cushion/color`
    // （`applyImplicitComponents`，物品默认组件就带颜色）。
    // `EntityType.create(createDefaultStackConfig(...))`: the stack's custom name
    // and `cushion/color` (the item's default components carry the colour).
    let mut color = 0;
    let mut custom_name = None;
    if let Some(stack) = ctx.stack {
        let patch = ComponentPatch::from_opaque(stack).unwrap_or_default();
        if let Some(ComponentValue::CushionColor(id)) =
            defaults::resolve(stack.item, &patch, data_component_type::CUSHION_COLOR)
        {
            color = (*id & 15) as u8;
        }
        custom_name = stack_custom_name(stack);
    } else if let Some(item_color) = cushion::color_of_item(ctx.item) {
        color = item_color;
    }
    let mut entity = world.prepare_entity(Entity::cushion(position, color));
    if let EntityKind::Cushion(data) = &mut entity.kind {
        data.base.custom_name = custom_name;
    }
    // `snapTo(position, Direction.fromYRot(rotation).toYRot(), 0)`。
    entity.y_rot = Direction::from_yaw(f64::from(ctx.rotation())).to_yaw();
    let uid = world.add_prepared_entity(entity);
    cushion::destroy_if_in_fire(world, uid);
    // `level.playSound(null, x, y, z, CUSHION_PLACE, BLOCKS, 0.75, 0.8)`：玩家自己也听得到。
    // `playSound(null, …, CUSHION_PLACE, BLOCKS, 0.75, 0.8)`, audible to the player too.
    world.play_sound(
        position,
        sounds::sound_event("minecraft:entity.cushion.place"),
        sounds::BLOCKS,
        0.75,
        0.8,
        false,
    );
    world.game_event(
        GameEvent::EntityPlace,
        position,
        EventContext {
            source_player: Some(ctx.actor.uid),
            ..Default::default()
        },
    );
    world.set_item_exchange(ItemExchange::Shrink);
    InteractionResult::Success
}
