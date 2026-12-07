//! 官方 `PotionItem.useOn`（喷溅、滞留药水的类继承它）：拿水瓶点泥土类方块，变成泥。
//!
//! Official `PotionItem.useOn`, inherited by splash and lingering potions: a water bottle
//! turns a `#convertible_to_mud` block into mud.

use mc_bamboo_core::Direction;
use mc_bamboo_data::{blocks, items, registries::particle_type, sounds, tags::block_tags};

use crate::{
    context::UseContext, game_event::GameEvent, interact::InteractionResult,
    item_exchange::ItemExchange, level::Effect, state::BlockState, world::World,
};

/// 溅起的水花粒子个数。
const SPLASH_PARTICLES: i32 = 5;

/// 手上是不是这三种药水之一：它们的类都是 `PotionItem` 或它的子类。
///
/// Whether the item is one of the three potions whose classes are `PotionItem` or its
/// subclasses.
pub(super) const fn is_potion(item: i32) -> bool {
    matches!(
        item,
        items::POTION | items::SPLASH_POTION | items::LINGERING_POTION
    )
}

/// `PotionItem.useOn`：点的不是底面、方块在 `#convertible_to_mud` 里、手上是没有自定义效果的
/// 水瓶时，在方块中心播 `GENERIC_SPLASH`，交还一个玻璃瓶（`ItemUtils.createFilledResult`），
/// 在方块上方用世界随机源撒 5 个水花，播 `BOTTLE_EMPTY`，发 `FLUID_PLACE`，再把方块换成泥，
/// 结果是 `SUCCESS`（`ItemStack.useOn` 据此记 `ITEM_USED`）。别的情况是 `PASS`。
///
/// `PotionItem.useOn`: on any face but the bottom of a `#convertible_to_mud` block, with a
/// water potion without custom effects, it plays `GENERIC_SPLASH`, hands back a glass
/// bottle, sends five splash particles from the level random, plays `BOTTLE_EMPTY`, emits
/// `FLUID_PLACE` and sets mud, returning `SUCCESS`. Otherwise `PASS`.
pub(super) fn use_on(world: &mut World, ctx: &UseContext) -> InteractionResult {
    let pos = ctx.clicked_pos();
    if ctx.clicked_face() == Direction::Down
        || !world
            .block_state(pos)
            .is_tagged(block_tags::CONVERTIBLE_TO_MUD)
        || !ctx.holds_water_potion()
    {
        return InteractionResult::Pass;
    }
    world.play_block_sound(
        pos,
        sounds::sound_event("minecraft:entity.generic.splash"),
        1.0,
        1.0,
    );
    world.set_item_exchange(ItemExchange::Fill {
        replacement: mc_bamboo_protocol::item::ItemStack::new(items::GLASS_BOTTLE, 1),
        limit_creative: true,
    });
    for _ in 0..SPLASH_PARTICLES {
        let x = f64::from(pos.x) + world.random().next_double();
        let y = f64::from(pos.y + 1);
        let z = f64::from(pos.z) + world.random().next_double();
        world.push_effect(Effect::Particles {
            particle: particle_type::SPLASH,
            position: mc_bamboo_core::Vec3::new(x, y, z),
            offset: mc_bamboo_core::Vec3::new(0.0, 0.0, 0.0),
            speed: 1.0,
            count: 1,
        });
    }
    world.play_block_sound(
        pos,
        sounds::sound_event("minecraft:item.bottle.empty"),
        1.0,
        1.0,
    );
    world.game_event_at_block(GameEvent::FluidPlace, pos, None, None);
    world.set_block_and_update(pos, BlockState(blocks::MUD));
    InteractionResult::Success
}
