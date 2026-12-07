//! 玻璃瓶和水瓶。
//!
//! 玻璃瓶先看满蜜的蜂巢，再看水标签里的流体。水不消失。失败时 `super.execute` 只抛一次，
//! 成功标志保持假，所以外层是 1001。装到东西时 `takeLiquid` 先在发射器那一格发 `FLUID_PICKUP`，
//! 再 `consumeWithRemainder`。
//! 药水不是不带自定义效果的水（`PotionContents.is(WATER)`），或者前方不是能变成泥巴的方块时，
//! 套一层默认抛出。否则在发射器顶上发 5 个溅射粒子（每个取两个 `nextDouble`），在发射器那一格
//! 放空瓶的声音、发 `FLUID_PLACE`，把目标换成泥巴，剩下玻璃瓶。
//!
//! Glass bottles and water potions.
//!
//! A glass bottle checks a full hive first, then a fluid in the water tag. The water stays.
//! Failure is `super.execute`, one throw, and success stays false, so the outer sound is 1001.
//! A filled result goes through `takeLiquid`: `FLUID_PICKUP` at the dispenser, then
//! `consumeWithRemainder`.
//! A potion that is not plain water without custom effects (`PotionContents.is(WATER)`), or a
//! target that cannot become mud, nests a default throw. Otherwise five splash particles go
//! out above the dispenser (two `nextDouble` draws each), the empty-bottle sound and
//! `FLUID_PLACE` happen at the dispenser, the target becomes mud, and a glass bottle is left.

use mc_bamboo_core::{BlockPos, Direction, Vec3};
use mc_bamboo_data::{
    BlockAncestor, blocks, items,
    registries::{data_component_type as kinds, particle_type},
    sounds::sound_event,
    tags::{block_tags, fluid_tags},
};
use mc_bamboo_protocol::{
    components::{ComponentValue, defaults},
    item::ItemStack,
};

use super::{Shot, consume_with_remainder, nested_default, throw_one};
use crate::{
    game_event::GameEvent,
    item_exchange::{water_potion_id, water_potion_stack},
    level::Effect,
    state::{BlockState, LEVEL_HONEY},
    world::World,
};

/// `BeehiveBlock.MAX_HONEY_LEVELS`。
const FULL_HONEY: i32 = 5;

pub(super) fn handles(item: i32) -> bool {
    item == items::GLASS_BOTTLE || item == items::POTION
}

pub(super) fn execute(
    world: &mut World,
    pos: BlockPos,
    facing: Direction,
    stack: ItemStack,
) -> Shot {
    if stack.item == items::GLASS_BOTTLE {
        glass_bottle(world, pos, facing, stack)
    } else {
        water_potion(world, pos, facing, stack)
    }
}

fn glass_bottle(world: &mut World, pos: BlockPos, facing: Direction, stack: ItemStack) -> Shot {
    let target = pos.relative(facing);
    let state = world.block_state(target);
    if full_hive(state) {
        world.set_block_and_update(target, state.with(LEVEL_HONEY, 0));
        let left = take_liquid(
            world,
            pos,
            facing,
            stack,
            ItemStack::new(items::HONEY_BOTTLE, 1),
        );
        return Shot::optional(left, true);
    }
    if world.fluid_state(target).is_tagged(fluid_tags::WATER) {
        let left = take_liquid(world, pos, facing, stack, water_potion_stack());
        return Shot::optional(left, true);
    }
    Shot::optional(throw_one(world, pos, facing, stack), false)
}

fn full_hive(state: BlockState) -> bool {
    state.is_tagged(block_tags::BEEHIVES)
        && state.is_a(BlockAncestor::BeehiveBlock)
        && state.get(LEVEL_HONEY) >= FULL_HONEY
}

/// `takeLiquid`：先在发射器那一格（不是目标格）发没有来源的 `FLUID_PICKUP`，再
/// `consumeWithRemainder`。
///
/// `takeLiquid`: a sourceless `FLUID_PICKUP` at the dispenser (not the target), then
/// `consumeWithRemainder`.
fn take_liquid(
    world: &mut World,
    pos: BlockPos,
    facing: Direction,
    stack: ItemStack,
    filled: ItemStack,
) -> ItemStack {
    world.game_event_at_block(GameEvent::FluidPickup, pos, None, None);
    consume_with_remainder(world, pos, facing, stack, filled)
}

fn water_potion(world: &mut World, pos: BlockPos, facing: Direction, stack: ItemStack) -> Shot {
    let target = pos.relative(facing);
    if !is_water(&stack)
        || !world
            .block_state(target)
            .is_tagged(block_tags::CONVERTIBLE_TO_MUD)
    {
        return Shot::plain(nested_default(world, pos, facing, stack));
    }
    // 五个溅射粒子，在发射器（不是目标格）的上面一层，每个先取 x 再取 z 的 `nextDouble`。
    // `sendParticles(SPLASH, x, y + 1, z, 1, 0, 0, 0, 1)`。
    //
    // Five splash particles one layer above the dispenser (not the target), drawing
    // `nextDouble` for x and then z: `sendParticles(SPLASH, x, y + 1, z, 1, 0, 0, 0, 1)`.
    for _ in 0..5 {
        let x = f64::from(pos.x) + world.random().next_double();
        let z = f64::from(pos.z) + world.random().next_double();
        world.push_effect(Effect::Particles {
            particle: particle_type::SPLASH,
            position: Vec3::new(x, f64::from(pos.y + 1), z),
            offset: Vec3::new(0.0, 0.0, 0.0),
            speed: 1.0,
            count: 1,
        });
    }
    world.play_block_sound(pos, sound_event("minecraft:item.bottle.empty"), 1.0, 1.0);
    world.game_event_at_block(GameEvent::FluidPlace, pos, None, None);
    world.set_block_and_update(target, BlockState(blocks::MUD));
    let left = consume_with_remainder(
        world,
        pos,
        facing,
        stack,
        ItemStack::new(items::GLASS_BOTTLE, 1),
    );
    Shot::plain(left)
}

/// `PotionContents.is(Potions.WATER)`：有基础药水、没有自定义效果，基础药水是水。
/// 没有药水组件时官方用空内容，不算水。
///
/// `PotionContents.is(Potions.WATER)`: a base potion, no custom effects, and the base is
/// water. Without the component the official empty contents are not water.
fn is_water(stack: &ItemStack) -> bool {
    let Some(water) = water_potion_id() else {
        return false;
    };
    match defaults::resolve(stack.item, &stack.patch(), kinds::POTION_CONTENTS) {
        Some(ComponentValue::PotionContents {
            potion: Some(id),
            custom_effects,
            ..
        }) => *id == water && custom_effects.is_empty(),
        _ => false,
    }
}
