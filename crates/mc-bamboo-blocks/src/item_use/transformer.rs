//! `BlockTransformer.transformBlock`：斧子、锄头、锹右键时按数据驱动的规则改方块。
//!
//! 规则是从官方注册表生成的，在 `mc_bamboo_data::block_transformers`。锄头翻生根泥土时
//! 在改方块之前按点击的面 `popResourceFromFace` 掉一根垂根。
//!
//! Hoeing rooted dirt calls `popResourceFromFace` for one hanging roots before the block changes.

use mc_bamboo_core::{BlockPos, Hand};
use mc_bamboo_data::{
    BlockAncestor, BlockPredicate, BlockTransform, BlockTransformer, StateProvider, StateRule,
    blocks, items,
};
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    behaviour::{common::item_of, machines::chest::connected_direction},
    context::UseContext,
    interact::InteractionResult,
    state::{BlockState, CHEST_TYPE, ChestType},
    world::{UPDATE_ALL_IMMEDIATE, World},
};

/// `transformBlock`：第一项给出新状态的规则生效。
pub(super) fn transform_block(
    world: &mut World,
    transformer: &BlockTransformer,
    ctx: &UseContext,
) -> InteractionResult {
    if has_blocking_item_use_intent(ctx) {
        return InteractionResult::Pass;
    }
    let pos = ctx.clicked_pos();
    let face = ctx.clicked_face().id();
    let found = transformer
        .transforms
        .iter()
        .filter(|transform| !transform.disallowed_faces.contains(&face))
        .find_map(|transform| Some((transform, optional_state(&transform.provider, world, pos)?)));
    let Some((transform, state)) = found else {
        return InteractionResult::Pass;
    };
    let old = world.block_state(pos);
    let state = fitted_to_neighbours(transform, world, state, pos);
    // `BlockTransformer` 先掉落再 `setBlock`。只有锄头翻生根泥土这一项带掉落表，结果是常量 1。
    // 耐久也在写方块之前扣，和官方 `transformBlock` 一样。
    //
    // Loot runs before `setBlock`. Only hoeing rooted dirt has a table, and it is a constant 1.
    // Durability is spent before the block write too, as in `transformBlock`.
    if world.block_state(pos).is(blocks::ROOTED_DIRT) {
        world.pop_resource_from_face(
            pos,
            ctx.clicked_face(),
            ItemStack::new(items::HANGING_ROOTS, 1),
        );
    }
    crate::durability::pay_for_transform(
        world,
        ctx,
        transform.consume_on_use,
        transform.item_damage_per_use,
    );
    world.set_block(pos, state, UPDATE_ALL_IMMEDIATE);
    // `transformBlock`：写方块之后按这一项配的音效和粒子出声，都跳过动手的玩家。
    if let Some(sound) = transform.sound {
        world.play_block_sound_except(pos, sound, 1.0, 1.0);
    }
    if transform.particle != 0 {
        world.level_event_except(transform.particle, pos, 0);
    }
    // 粒子之后 `gameEvent(BLOCK_CHANGE, pos, Context.of(player, newState))`。
    let context = crate::game_event::dispatch::EventContext::for_actor(ctx.actor, Some(state));
    world.game_event(
        crate::game_event::GameEvent::BlockChange,
        crate::world::block_center_public(pos),
        context,
    );
    // `transformType == COPPER_CHEST`：涂蜡和刮削也给大箱子的另一半发 `BLOCK_CHANGE`（状态在
    // 写入后重读），再把粒子发过去。
    //
    // `transformType == COPPER_CHEST`: waxing and scraping also emit `BLOCK_CHANGE` for the
    // other half of a double chest (state read after the write), then send it the particle.
    if transform.copper_chest
        && old.is_a(BlockAncestor::CopperChestBlock)
        && old.get(CHEST_TYPE) != ChestType::Single
    {
        let neighbor = pos.relative(connected_direction(old));
        let neighbor_state = world.block_state(neighbor);
        let context =
            crate::game_event::dispatch::EventContext::for_actor(ctx.actor, Some(neighbor_state));
        world.game_event(
            crate::game_event::GameEvent::BlockChange,
            crate::world::block_center_public(neighbor),
            context,
        );
        if transform.particle != 0 {
            world.level_event_except(transform.particle, neighbor, 0);
        }
    }
    InteractionResult::Success
}

/// `playerHasBlockingItemUseIntent`：副手拿着盾、没有蹲下时，主手的右键是举盾。
fn has_blocking_item_use_intent(ctx: &UseContext) -> bool {
    ctx.hand == Hand::Main
        && item_of(ctx.actor.off_hand).is_some_and(|item| item.blocks_attacks)
        && !ctx.is_secondary_use_active()
}

/// `updateFromNeighbors` 为真时按六个邻居更新一遍。铜门和铜箱子不更新，另一半由写入后的形状更新跟上。
fn fitted_to_neighbours(
    transform: &BlockTransform,
    world: &mut World,
    state: BlockState,
    pos: BlockPos,
) -> BlockState {
    if transform.update_from_neighbors {
        world.update_from_neighbour_shapes(state, pos)
    } else {
        state
    }
}

/// `BlockStateProvider.getOptionalState`：只有按规则选的提供器会什么也不给。
fn optional_state(provider: &StateProvider, world: &World, pos: BlockPos) -> Option<BlockState> {
    match provider {
        StateProvider::RuleBased { rules, fallback } => rule_based(rules, *fallback, world, pos),
        _ => Some(state_of(provider, world, pos)),
    }
}

/// `BlockStateProvider.getState`。
fn state_of(provider: &StateProvider, world: &World, pos: BlockPos) -> BlockState {
    match provider {
        StateProvider::Simple(state) => BlockState(*state),
        StateProvider::CopyProperties(source) => {
            state_of(source, world, pos).with_properties_of(world.block_state(pos))
        }
        StateProvider::RuleBased { .. } => {
            optional_state(provider, world, pos).unwrap_or_else(|| world.block_state(pos))
        }
    }
}

/// `RuleBasedStateProvider.getOptionalState`：成立的规则给不出状态时接着试下一条。
fn rule_based(
    rules: &[StateRule],
    fallback: Option<&StateProvider>,
    world: &World,
    pos: BlockPos,
) -> Option<BlockState> {
    rules
        .iter()
        .filter(|rule| test(&rule.if_true, world, pos))
        .find_map(|rule| optional_state(&rule.then, world, pos))
        .or_else(|| optional_state(fallback?, world, pos))
}

/// `BlockPredicate.test`。
fn test(predicate: &BlockPredicate, world: &World, pos: BlockPos) -> bool {
    match predicate {
        BlockPredicate::MatchingBlocks { offset, blocks } => {
            let id = world.block_state(offset_of(pos, *offset)).block_id();
            blocks.iter().any(|&block| block as usize == id)
        }
        BlockPredicate::MatchingBlockTag { offset, tag } => {
            world.block_state(offset_of(pos, *offset)).is_tagged(*tag)
        }
        BlockPredicate::AllOf(predicates) => predicates.iter().all(|part| test(part, world, pos)),
    }
}

fn offset_of(pos: BlockPos, [dx, dy, dz]: [i32; 3]) -> BlockPos {
    pos.offset(dx, dy, dz)
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{Axis, BlockPos, Direction};
    use mc_bamboo_data::{blocks, items};

    use crate::{
        BlockHit, InteractionResult,
        state::{AXIS, BlockState, DOUBLE_BLOCK_HALF, DoubleBlockHalf, MOISTURE, WATERLOGGED},
        testing::{TestLevel, actor_holding, top_hit, use_item},
    };

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    fn side_hit(pos: BlockPos, face: Direction) -> BlockHit {
        BlockHit {
            face,
            ..top_hit(pos)
        }
    }

    #[test]
    fn an_axe_strips_a_log_and_keeps_its_axis() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::OAK_LOG).with(AXIS, Axis::X));
        let outcome = use_item(&mut level, &actor_holding(items::IRON_AXE), top_hit(POS));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(
            level.get(POS),
            BlockState(blocks::STRIPPED_OAK_LOG).with(AXIS, Axis::X)
        );
    }

    #[test]
    fn an_axe_scrapes_and_unwaxes_copper() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::EXPOSED_COPPER));
        use_item(&mut level, &actor_holding(items::STONE_AXE), top_hit(POS));
        assert_eq!(level.get(POS), BlockState(blocks::COPPER_BLOCK));

        level.set(
            POS,
            BlockState(blocks::WAXED_CUT_COPPER_SLAB).with(WATERLOGGED, true),
        );
        use_item(&mut level, &actor_holding(items::STONE_AXE), top_hit(POS));
        assert_eq!(
            level.get(POS),
            BlockState(blocks::CUT_COPPER_SLAB).with(WATERLOGGED, true)
        );
    }

    #[test]
    fn scraping_one_half_of_a_door_changes_the_other_half_too() {
        let mut level = TestLevel::new();
        let lower = BlockState(blocks::WEATHERED_COPPER_DOOR);
        level.set(POS.below(), BlockState(blocks::STONE));
        level.set(POS, lower);
        level.set(
            POS.above(),
            lower.with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper),
        );
        // 不蹲着时铜门自己接住右键，开门。
        let mut actor = actor_holding(items::GOLDEN_AXE);
        actor.secondary_use = true;
        use_item(&mut level, &actor, top_hit(POS));
        assert_eq!(level.get(POS), BlockState(blocks::EXPOSED_COPPER_DOOR));
        assert_eq!(
            level.get(POS.above()),
            BlockState(blocks::EXPOSED_COPPER_DOOR).with(DOUBLE_BLOCK_HALF, DoubleBlockHalf::Upper)
        );
    }

    #[test]
    fn a_shovel_makes_a_path_only_from_above_with_air_on_top() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::GRASS_BLOCK));
        let below = use_item(
            &mut level,
            &actor_holding(items::WOODEN_SHOVEL),
            side_hit(POS, Direction::Down),
        );
        assert_eq!(below.result, InteractionResult::Pass);
        level.set(POS.above(), BlockState(blocks::STONE));
        use_item(
            &mut level,
            &actor_holding(items::WOODEN_SHOVEL),
            top_hit(POS),
        );
        assert!(level.get(POS).is(blocks::GRASS_BLOCK));

        level.set(POS.above(), BlockState::AIR);
        let side = use_item(
            &mut level,
            &actor_holding(items::WOODEN_SHOVEL),
            side_hit(POS, Direction::North),
        );
        assert_eq!(side.result, InteractionResult::Success);
        assert_eq!(level.get(POS), BlockState(blocks::DIRT_PATH));
    }

    #[test]
    fn a_hoe_tills_dirt_and_turns_coarse_and_rooted_dirt_into_dirt() {
        let mut level = TestLevel::new();
        let hoe = actor_holding(items::DIAMOND_HOE);
        level.set(POS, BlockState(blocks::DIRT));
        use_item(&mut level, &hoe, top_hit(POS));
        assert_eq!(
            level.get(POS),
            BlockState(blocks::FARMLAND).with(MOISTURE, 0)
        );

        level.set(POS, BlockState(blocks::COARSE_DIRT));
        use_item(&mut level, &hoe, top_hit(POS));
        assert_eq!(level.get(POS), BlockState(blocks::DIRT));

        // 生根泥土不看上面是不是空气，也不挑面。
        level.set(POS, BlockState(blocks::ROOTED_DIRT));
        level.set(POS.above(), BlockState(blocks::STONE));
        use_item(&mut level, &hoe, side_hit(POS, Direction::Down));
        assert_eq!(level.get(POS), BlockState(blocks::DIRT));
    }

    #[test]
    fn a_shield_in_the_off_hand_keeps_the_axe_from_stripping() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::BIRCH_WOOD));
        let mut actor = actor_holding(items::IRON_AXE);
        actor.off_hand = items::SHIELD;
        let outcome = use_item(&mut level, &actor, top_hit(POS));
        assert_eq!(outcome.result, InteractionResult::Pass);
        assert!(level.get(POS).is(blocks::BIRCH_WOOD));

        // 蹲着的时候不举盾，斧子照常去皮。
        actor.secondary_use = true;
        use_item(&mut level, &actor, top_hit(POS));
        assert!(level.get(POS).is(blocks::STRIPPED_BIRCH_WOOD));
    }
}
