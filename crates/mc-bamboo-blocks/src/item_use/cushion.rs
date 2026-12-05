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

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{registries::data_component_type, sounds, tags::block_tags};
use mc_bamboo_nbt::Tag;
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
    let cushion_types = [mc_bamboo_data::registries::entity_type::CUSHION];
    let mut occupied = false;
    world.level().entities_table().for_each_row_by_home_section(
        bounds,
        Some(&cushion_types),
        &mut |row| {
            if !row.public.removed {
                occupied = true;
            }
        },
    );
    if occupied {
        return InteractionResult::Fail;
    }
    // `EntityType.create(createDefaultStackConfig(...))`：物品的自定义名和 `cushion/color`
    // （`applyImplicitComponents`，物品默认组件就带颜色）。
    // `EntityType.create(createDefaultStackConfig(...))`: the stack's custom name
    // and `cushion/color` (the item's default components carry the colour).
    let color = cushion::color_of_item(ctx.item).unwrap_or_default();
    let mut entity = world.prepare_entity(Entity::cushion(position, color));
    if let Some(stack) = ctx.stack {
        let patch = ComponentPatch::from_opaque(stack).unwrap_or_default();
        if let EntityKind::Cushion(data) = &mut entity.kind {
            data.color =
                match defaults::resolve(stack.item, &patch, data_component_type::CUSHION_COLOR) {
                    Some(ComponentValue::CushionColor(id)) => (*id & 15) as u8,
                    _ => 0,
                };
            data.base.custom_name = stack_custom_name(stack);
        }
        if let Some(ComponentValue::EntityData(data)) =
            defaults::resolve(stack.item, &patch, data_component_type::ENTITY_DATA)
            && data.kind == cushion::ENTITY_TYPE
        {
            apply_entity_data(&mut entity, &data.tag);
        }
    }
    entity.position = position;
    entity.old_position = position;
    if let EntityKind::Cushion(data) = &mut entity.kind {
        data.pos = BlockPos::containing(position);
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

/// 物品的实体数据在普通物品组件之后读入，保留新实体的身份和随机源。
///
/// Load the item's entity data after its implicit components, retaining identity and random state.
fn apply_entity_data(entity: &mut Entity, fields: &[(String, Tag)]) {
    let Ok(mut save) = crate::archive::write_entity(&entity.clone().split()) else {
        return;
    };
    let patch = Tag::Compound(
        fields
            .iter()
            .filter(|(k, _)| k != "id" && k != "UUID")
            .cloned()
            .collect(),
    );
    save.merge_from(&patch);
    if let Ok(Some(row)) = crate::archive::read_entity(&save, entity.id) {
        let random = entity.random;
        *entity = row.into_entity();
        entity.random = random;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        BlockState, BlockTicks,
        testing::{TestLevel, actor_holding, top_hit},
    };
    use mc_bamboo_core::Hand;
    use mc_bamboo_data::{blocks, items, registries::entity_type};
    use mc_bamboo_protocol::{
        components::{PatchEntry, TypedEntityData},
        item::ItemStack,
    };

    #[test]
    fn cushion_placement_loads_matching_entity_data_before_snapping() {
        let pos = BlockPos::new(1, 63, 1);
        for kind in [entity_type::CUSHION, entity_type::COW] {
            let mut level = TestLevel::new();
            level.set(pos, BlockState(blocks::STONE).default_state());
            let mut ticks = BlockTicks::default();
            let mut world = World::new(&mut level, &mut ticks);
            let actor = actor_holding(items::RED_CUSHION);
            let hit = top_hit(pos);
            let mut stack = ItemStack::new(items::RED_CUSHION, 1);
            let Tag::Compound(tag) = mc_bamboo_nbt::parse_snbt(
                "{UUID:[I;1,2,3,4],Pos:[9d,9d,9d],Rotation:[43f,50f],block_pos:[I;9,9,9],color:blue,Silent:1b,CustomName:'Foam'}",
            ).unwrap() else { unreachable!() };
            let mut patch = ComponentPatch::new();
            patch.put(
                data_component_type::ENTITY_DATA,
                PatchEntry::Set(ComponentValue::EntityData(TypedEntityData { kind, tag })),
            );
            (stack.added, stack.removed) = patch.to_opaque();
            let ctx = UseContext {
                stack: Some(&stack),
                ..UseContext::new(&actor, Hand::Main, hit)
            };
            assert_eq!(use_on(&mut world, &ctx), InteractionResult::Success);
            let seat = world.live_entities().pop().unwrap();
            assert_eq!(seat.position, hit.location);
            assert_eq!(seat.y_rot, 0.0);
            let seat_uuid = seat.uuid;
            let EntityKind::Cushion(c) = seat.kind else {
                unreachable!()
            };
            assert_eq!(c.pos, pos.above());
            let matched = kind == entity_type::CUSHION;
            assert_eq!(c.color, if matched { 11 } else { 14 });
            assert_eq!(c.base.silent, matched);
            assert_eq!(
                c.base.custom_name,
                matched.then(|| Tag::String("Foam".into()))
            );
            assert_ne!(seat_uuid, [0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0, 4]);
        }
    }
}
