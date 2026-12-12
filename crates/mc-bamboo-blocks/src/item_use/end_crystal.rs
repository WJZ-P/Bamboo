//! 末影水晶物品的 `useOn`：官方 `EndCrystalItem.useOn`。
//!
//! 点的必须是黑曜石或基岩，上面一格是空气，`(x, y, z)` 到 `(x+1, y+2, z+1)` 里没有实体；
//! 然后在上面一格的底心放一颗不显示底座的水晶，发 `ENTITY_PLACE`；有龙战的维度（末地）里
//! 报 [`Effect::DragonRespawnTry`]（龙战的 `tryRespawn` 在游戏层），最后减一个。
//!
//! `EndCrystalItem.useOn`: obsidian or bedrock below, air above, no entity in
//! the two-block box; then a crystal without its base at the bottom centre of
//! the cell above, `ENTITY_PLACE`, the dragon fight's `tryRespawn` in the end
//! (reported as [`Effect::DragonRespawnTry`]), and one item used.

use mc_bamboo_core::{Aabb, Vec3};
use mc_bamboo_data::blocks;

use crate::{
    Effect,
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
    let mut entity_blocks = false;
    world
        .level()
        .entities_table()
        .for_each_row_by_home_section(bounds, None, &mut |row| {
            if !row.public.removed {
                entity_blocks = true;
            }
        });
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
    if world.refuses_placement(ctx.actor.uid, &entity) {
        return InteractionResult::Fail;
    }
    world.add_prepared_entity(entity);
    // `level.gameEvent(player, ENTITY_PLACE, above)`。
    world.game_event(
        GameEvent::EntityPlace,
        Vec3::new(x + 0.5, y + 0.5, z + 0.5),
        EventContext::for_actor(ctx.actor, None),
    );
    // `level.getDragonFight() != null` → `tryRespawn()`：龙战在游戏层。
    // `tryRespawn()` when the level has a dragon fight; the fight lives in the game layer.
    if world.dimension().has_ender_dragon_fight {
        world.push_effect(Effect::DragonRespawnTry);
    }
    world.set_item_exchange(ItemExchange::Shrink);
    InteractionResult::Success
}
