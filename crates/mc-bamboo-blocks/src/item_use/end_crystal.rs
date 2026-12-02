//! 末影水晶物品的 `useOn`：官方 `EndCrystalItem.useOn`。
//!
//! 点的必须是黑曜石或基岩，上面一格是空气，`(x, y, z)` 到 `(x+1, y+2, z+1)` 里没有实体；
//! 然后在上面一格的底心放一颗不显示底座的水晶，发 `ENTITY_PLACE`，减一个。龙战的
//! `tryRespawn`（重生龙）是第 3 期的事，这里不调。
//!
//! `EndCrystalItem.useOn`: obsidian or bedrock below, air above, no entity in
//! the two-block box; then a crystal without its base at the bottom centre of
//! the cell above, `ENTITY_PLACE`, and one item used. The dragon fight's
//! `tryRespawn` belongs to phase 3 and is not called.

use mc_bamboo_core::{Aabb, Vec3};
use mc_bamboo_data::blocks;

use crate::{
    context::UseContext,
    entity::{EntityKind, end_crystal},
    game_event::{GameEvent, dispatch::EventContext},
    interact::InteractionResult,
    item_exchange::ItemExchange,
    world::World,
};

/// `EndCrystalItem.useOn`。
pub(super) fn use_on(world: &mut World, ctx: &UseContext) -> InteractionResult {
    let pos = ctx.clicked_pos();
    let state = world.block_state(pos);
    if !state.is(blocks::OBSIDIAN) && !state.is(blocks::BEDROCK) {
        return InteractionResult::Fail;
    }
    let above = pos.above();
    // `level.isEmptyBlock(above)`：`getBlockState(above).isAir()`。
    if !world.block_state(above).is_air() {
        return InteractionResult::Fail;
    }
    let (x, y, z) = (f64::from(above.x), f64::from(above.y), f64::from(above.z));
    let bounds = Aabb::new(x, y, z, x + 1.0, y + 2.0, z + 1.0);
    // `level.getEntities(null, aabb).isEmpty()`：和盔甲架一样，交互者自己（0.6 × 1.8 的盒）、
    // 实体表里的实体、别的玩家（`is_unobstructed`）都算。
    // `level.getEntities(null, aabb).isEmpty()`: as for the armour stand, the
    // actor, the entity table and the other players all count.
    let actor = ctx.actor.position;
    let actor_box = Aabb::new(
        actor.x - 0.3,
        actor.y,
        actor.z - 0.3,
        actor.x + 0.3,
        actor.y + 1.8,
        actor.z + 0.3,
    );
    let entity_blocks = world
        .level()
        .entities_table()
        .iter_public()
        .any(|public| !public.removed && bounds.intersects(public.bounding_box()));
    if bounds.intersects(actor_box)
        || entity_blocks
        || !world.level().is_unobstructed(std::slice::from_ref(&bounds))
    {
        return InteractionResult::Fail;
    }
    // `new EndCrystal(level, x + 0.5, y, z + 0.5)`、`setShowBottom(false)`、`addFreshEntity`。
    let mut entity = world.prepare_entity(end_crystal::entity(Vec3::new(x + 0.5, y, z + 0.5)));
    if let EntityKind::EndCrystal(crystal) = &mut entity.kind {
        crystal.show_bottom = false;
    }
    world.add_prepared_entity(entity);
    // `level.gameEvent(player, ENTITY_PLACE, above)`。
    world.game_event(
        GameEvent::EntityPlace,
        Vec3::new(x + 0.5, y + 0.5, z + 0.5),
        EventContext {
            source_player: Some(ctx.actor.uid),
            ..Default::default()
        },
    );
    world.set_item_exchange(ItemExchange::Shrink);
    InteractionResult::Success
}
