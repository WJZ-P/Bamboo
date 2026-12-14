//! 物品放置方块，对应官方的 `BlockItem` 和它的子类。
//!
//! 官方每个物品类覆盖 `BlockItem` 的不同步骤，这里用 [`ItemKind`] 在这几个步骤上分支：
//!
//! | 官方类 | 不同的步骤 |
//! |---|---|
//! | `StandingAndWallBlockItem` 和子类 | `getPlacementState` |
//! | `HangingSignItem` | `canPlace` 多一个判定 |
//! | `DoubleHighBlockItem` | `placeBlock` 先清空上方一格 |
//! | `PlaceOnWaterBlockItem` | `useOn` 什么也不做，放置走 `use` |
//! | `GameMasterBlockItem` | `getPlacementState` 要权限 |
//! | `ScaffoldingBlockItem` | `updatePlacementContext`、`mustSurvive` |
//! | `SolidBucketItem` | `useOn` 之后换成空桶，创造模式不换 |

use mc_bamboo_core::{BlockPos, Direction, Hand};
use mc_bamboo_data::{Item, ItemKind, blocks};

use crate::{
    behaviour::{
        behaviour_of,
        common::{SCAFFOLDING_MAX_DISTANCE, block_by_id, item_of, scaffolding_distance},
        state_for_placement,
    },
    context::{Actor, BlockHit, PlaceContext, UseContext},
    interact::InteractionResult,
    item_exchange::ItemExchange,
    shape::CollisionContext,
    state::BlockState,
    world::{ClipFluid, UPDATE_ALL_IMMEDIATE, UPDATE_KNOWN_SHAPE, World, miss},
};

/// 脚手架横着最多长这么远。
const SCAFFOLDING_MAX_HORIZONTAL: i32 = 7;

/// `Item.useOn`：方块物品在这里放置，别的物品走 [`item_use`](crate::item_use)。
pub(crate) fn use_on(
    world: &mut World,
    ctx: &UseContext,
    may_place: impl FnOnce(&mut World, BlockPos, BlockState) -> bool,
) -> InteractionResult {
    match item_of(ctx.item) {
        Some(item) if item.kind == ItemKind::PlaceOnWater => InteractionResult::Pass,
        Some(item) if item.block.is_some() => block_item_use_on(world, item, *ctx, may_place),
        Some(item) => crate::item_use::use_on(world, item, ctx),
        None => InteractionResult::Pass,
    }
}

/// `Item.use` 里方块物品的部分：只有 `PlaceOnWaterBlockItem` 用它放置。
pub(crate) fn use_in_air(
    world: &mut World,
    actor: &Actor,
    hand: Hand,
    may_place: impl FnOnce(&mut World, BlockPos, BlockState) -> bool,
) -> InteractionResult {
    let Some(item) = item_of(actor.item_in(hand)) else {
        return InteractionResult::Pass;
    };
    if item.kind != ItemKind::PlaceOnWater {
        return InteractionResult::Pass;
    }
    let (from, to) = actor.view_segment();
    // 官方不看结果是不是 `MISS`，没碰到东西时也拿视线的终点去放。
    let hit = world
        .clip(from, to, ClipFluid::SourceOnly, actor.main_hand)
        .unwrap_or_else(|| miss(from, to));
    let above = BlockHit {
        pos: hit.pos.above(),
        ..hit
    };
    block_item_use_on(world, item, UseContext::new(actor, hand, above), may_place)
}

/// 方块物品放置的方块。
fn block_of(item: &Item) -> &'static mc_bamboo_data::Block {
    block_by_id(item.block.expect("这里只处理方块物品"))
}

/// `BlockItem.useOn`。
fn block_item_use_on(
    world: &mut World,
    item: &Item,
    ctx: UseContext,
    may_place: impl FnOnce(&mut World, BlockPos, BlockState) -> bool,
) -> InteractionResult {
    let place_ctx = PlaceContext::new(ctx, world);
    let Some(result) = place(world, item, place_ctx, true, may_place) else {
        return InteractionResult::Fail;
    };
    if result.consumes_action() {
        // `SolidBucketItem.useOn`：放成功后 `setItemInHand(BucketItem.getEmptySuccessItem)`，
        // 生存模式换成新的空桶，创造模式原样。
        //
        // `SolidBucketItem.useOn`: after a successful place, `setItemInHand(getEmptySuccessItem)`
        // swaps in a fresh empty bucket in survival and keeps the stack in creative.
        if item.kind == ItemKind::SolidBucket {
            world.set_item_exchange(ItemExchange::EmptyBucket);
        }
        return result;
    }
    // 官方放置失败后的 `Item.use`：能吃的方块物品开始吃。创造模式总能吃，结果是 `CONSUME`。
    // `startUsingItem` 和它的 `ITEM_INTERACT_START` 在游戏层，这里只记下来。
    //
    // The `Item.use` official falls back to: an edible block item starts being eaten. The game
    // layer runs `startUsingItem` and its `ITEM_INTERACT_START`; this only records it.
    if item.consumable {
        world.set_starts_using_item();
        return InteractionResult::Consume;
    }
    result
}

/// `ShulkerBoxDispenseBehavior` 用的 `BlockItem.place`。玩家是 null，放置音效不跳过任何人。
/// 数量由调用方在成功之后减，和 `itemStack.consume(1, null)` 一样。
///
/// `BlockItem.place` for `ShulkerBoxDispenseBehavior`. The player is null, so the place sound
/// skips nobody. The caller shrinks the stack after success, matching `consume(1, null)`.
pub(crate) fn place_from_dispenser(
    world: &mut World,
    item_id: i32,
    pos: BlockPos,
    clicked_face: Direction,
) -> bool {
    let Some(item) = item_of(item_id) else {
        return false;
    };
    if item.block.is_none() {
        return false;
    }
    let ctx = PlaceContext::directional(world, pos, clicked_face);
    place(world, item, ctx, false, |_, _, _| true).is_some_and(InteractionResult::consumes_action)
}

/// `BlockItem.place`。
///
/// `by_player` 为真时是玩家放的：放置音效跳过这名玩家，最后 `consume(1, player)` 扣一个
/// （记成 [`ItemExchange::Shrink`]，创造模式由游戏层跳过）。发射器的上下文没有玩家，传假，
/// 数量由调用方自己减。
///
/// When `by_player` is set a player placed the block: the place sound skips them and the final
/// `consume(1, player)` takes one (recorded as [`ItemExchange::Shrink`]; the game layer skips
/// it in creative). A dispenser has no player, passes false and shrinks the stack itself.
fn place(
    world: &mut World,
    item: &Item,
    ctx: PlaceContext,
    by_player: bool,
    may_place: impl FnOnce(&mut World, BlockPos, BlockState) -> bool,
) -> Option<InteractionResult> {
    if !ctx.can_place(world) {
        return Some(InteractionResult::Fail);
    }
    let Some(ctx) = update_placement_context(world, item, ctx) else {
        return Some(InteractionResult::Fail);
    };
    let Some(state) = placement_state(world, item, &ctx, by_player) else {
        return Some(InteractionResult::Fail);
    };
    if !may_place(world, ctx.clicked_pos(), state) {
        return None;
    }
    if !place_block(world, item, &ctx, state) {
        return Some(InteractionResult::Fail);
    }

    let pos = ctx.clicked_pos();
    let placed = world.block_state(pos);
    if placed.is_same_block(state) {
        // 官方接着是 `updateBlockStateFromTag`、`updateCustomBlockEntityTag` 和
        // `updateBlockEntityComponents`：物品上的组件要搬进方块实体。组件在
        // `mc-bamboo-protocol`，这一层看不见，所以只记下位置，见 [`World::placed_at`]。
        world.set_placed_at(pos);
        // `updateBlockEntityComponents` 的 `setChanged`：没有模拟输出的方块也会告诉比较器。
        if placed.has_block_entity() {
            world.update_neighbour_for_output_signal(pos, placed.block());
            // `ShelfBlockEntity.setChanged()` 发无源的 `BLOCK_ACTIVATE`，受影响状态是放下的架子。
            // `ShelfBlockEntity.setChanged()` emits a sourceless `BLOCK_ACTIVATE` with the shelf.
            if placed.is_a(mc_bamboo_data::BlockAncestor::ShelfBlock) {
                world.game_event_at_block(
                    crate::game_event::GameEvent::BlockActivate,
                    pos,
                    None,
                    Some(placed),
                );
            }
        }
        placed.set_placed_by(world, pos, ctx.actor);
    }
    // `BlockItem.place`：音量和音高跟着 `setPlacedBy` 之前读到的 `placedState`。
    let sound_type = placed.sound_type();
    let sound = item.place_sound.map_or(sound_type.place_sound, |id| {
        u16::try_from(id).expect("音效事件的注册表 ID 在 u16 范围内")
    });
    let volume = (sound_type.volume + 1.0) / 2.0;
    let pitch = sound_type.pitch * 0.8;
    if by_player {
        world.play_block_sound_except(pos, sound, volume, pitch);
    } else {
        world.play_block_sound(pos, sound, volume, pitch);
    }
    // `BlockItem.place` 在放完方块、发完音效之后发 BLOCK_PLACE。
    let event_context = if by_player {
        crate::game_event::dispatch::EventContext::for_actor(ctx.actor, Some(placed))
    } else {
        crate::game_event::dispatch::EventContext::for_state(placed)
    };
    world.game_event(
        crate::game_event::GameEvent::BlockPlace,
        crate::world::block_center_public(pos),
        event_context,
    );
    // `itemStack.consume(1, player)`：放下的方块不论是新放、合并台阶还是叠蜡烛都扣一个。
    // 物品栏由游戏层改，组件在那之前已经搬进方块实体。
    //
    // `itemStack.consume(1, player)`: a new block, a merged slab or another candle all take
    // one. The game layer edits the inventory after the components have moved into the block
    // entity.
    if by_player {
        world.set_item_exchange(ItemExchange::Shrink);
    }
    Some(InteractionResult::Success)
}

/// `BlockItem.updatePlacementContext`。
fn update_placement_context<'a>(
    world: &World,
    item: &Item,
    ctx: PlaceContext<'a>,
) -> Option<PlaceContext<'a>> {
    if item.kind == ItemKind::Scaffolding {
        scaffolding_placement_context(world, ctx)
    } else {
        Some(ctx)
    }
}

/// `ScaffoldingBlockItem.updatePlacementContext`：点在脚手架上时，新的一格长在这一串的末端。
fn scaffolding_placement_context<'a>(
    world: &World,
    ctx: PlaceContext<'a>,
) -> Option<PlaceContext<'a>> {
    let pos = ctx.clicked_pos();
    if !world.block_state(pos).is(blocks::SCAFFOLDING) {
        let reachable = scaffolding_distance(world, pos) != SCAFFOLDING_MAX_DISTANCE;
        return reachable.then_some(ctx);
    }

    let direction = scaffolding_growth_direction(&ctx);
    let mut horizontal_distance = 0;
    let mut placement_pos = pos.relative(direction);
    while horizontal_distance < SCAFFOLDING_MAX_HORIZONTAL {
        // 官方在这里给太高的情况发提示，提示不影响世界。
        if !world.is_in_world_bounds(placement_pos) {
            return None;
        }
        let replaced = world.block_state(placement_pos);
        if !replaced.is(blocks::SCAFFOLDING) {
            return replaced
                .can_be_replaced(&ctx, world)
                .then(|| ctx.at(placement_pos, direction, world));
        }
        placement_pos = placement_pos.relative(direction);
        if direction.axis().is_horizontal() {
            horizontal_distance += 1;
        }
    }
    None
}

fn scaffolding_growth_direction(ctx: &PlaceContext) -> Direction {
    if ctx.is_secondary_use_active() {
        if ctx.is_inside() {
            ctx.clicked_face().opposite()
        } else {
            ctx.clicked_face()
        }
    } else if ctx.clicked_face() == Direction::Up {
        ctx.horizontal_direction()
    } else {
        Direction::Up
    }
}

/// `BlockItem.getPlacementState`。
fn placement_state(
    world: &mut World,
    item: &Item,
    ctx: &PlaceContext,
    by_player: bool,
) -> Option<BlockState> {
    // 世界方块事件（Paper 的 `BlockCanBuildEvent`）可以改官方的能否放置；没人听时只测一位。
    // The world block event may override placeability; unheard it costs one bit test.
    let player = by_player.then_some(ctx.actor.uid);
    match item.kind {
        ItemKind::StandingAndWall
        | ItemKind::Banner
        | ItemKind::HangingSign
        | ItemKind::PlayerHead => {
            let state = standing_or_wall_state(world, item, ctx)?;
            let pos = ctx.clicked_pos();
            let buildable = world.is_unobstructed(state, pos, CollisionContext::Empty);
            world
                .can_build(player, pos, state, buildable)
                .then_some(state)
        }
        // `GameMasterBlockItem.getPlacementState`：没有 `canUseGameMasterBlocks` 时返回 null。
        //
        // `GameMasterBlockItem.getPlacementState` returns null without `canUseGameMasterBlocks`.
        ItemKind::GameMaster if !ctx.actor.can_use_game_master_blocks => None,
        _ => {
            let block = block_of(item);
            behaviour_of(block.class).before_placement(block, ctx, world);
            let state = state_for_placement(block, ctx, world)?;
            let buildable = can_place(world, item, ctx, state);
            world
                .can_build(player, ctx.clicked_pos(), state, buildable)
                .then_some(state)
        }
    }
}

/// `BlockItem.canPlace`。
fn can_place(world: &World, item: &Item, ctx: &PlaceContext, state: BlockState) -> bool {
    let pos = ctx.clicked_pos();
    // `ScaffoldingBlockItem.mustSurvive` 是假：能放就放，放不住的下一刻自己掉下去。
    let must_survive = item.kind != ItemKind::Scaffolding;
    (!must_survive || state.can_survive(world, pos))
        && world.is_unobstructed(state, pos, CollisionContext::Placement)
}

/// `StandingAndWallBlockItem.getPlacementState` 的前半：按视线找第一个放得住的朝向。
/// 后半的 `isUnobstructed` 由调用方连同能否放置事件一起做。
///
/// The first half of `StandingAndWallBlockItem.getPlacementState`: the first survivable
/// facing along the view. The caller does the `isUnobstructed` half with the build event.
fn standing_or_wall_state(world: &World, item: &Item, ctx: &PlaceContext) -> Option<BlockState> {
    let wall_block = block_by_id(item.wall_block.expect("这种物品一定有挂墙变体"));
    let attachment = Direction::from_id(item.attachment.expect("这种物品一定有贴附方向"));
    let wall_state = state_for_placement(wall_block, ctx, world);
    let pos = ctx.clicked_pos();

    ctx.nearest_looking_directions()
        .into_iter()
        .filter(|&direction| direction != attachment.opposite())
        .filter_map(|direction| {
            if direction == attachment {
                state_for_placement(block_of(item), ctx, world)
            } else {
                wall_state
            }
        })
        .find(|&candidate| can_place_on_wall_item(world, item, candidate, pos))
}

/// `StandingAndWallBlockItem.canPlace`。
fn can_place_on_wall_item(world: &World, item: &Item, state: BlockState, pos: BlockPos) -> bool {
    if item.kind == ItemKind::HangingSign
        && !state
            .behaviour()
            .can_place_from_hanging_sign_item(state, world, pos)
    {
        return false;
    }
    state.can_survive(world, pos)
}

/// `BlockItem.placeBlock`。
fn place_block(world: &mut World, item: &Item, ctx: &PlaceContext, state: BlockState) -> bool {
    let pos = ctx.clicked_pos();
    if item.kind == ItemKind::DoubleHigh {
        clear_above(world, pos);
    }
    world.set_block(pos, state, UPDATE_ALL_IMMEDIATE)
}

/// `DoubleHighBlockItem.placeBlock`：先把上方一格清空，放下半时 `setPlacedBy` 才放得进上半。
fn clear_above(world: &mut World, pos: BlockPos) {
    let above = pos.above();
    let cleared = if world.is_water_at(above) {
        BlockState::WATER
    } else {
        BlockState::AIR
    };
    world.set_block(above, cleared, UPDATE_ALL_IMMEDIATE | UPDATE_KNOWN_SHAPE);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{
        BlockTicks,
        state::{SLAB_TYPE, SlabType, WATERLOGGED},
        testing::{TestLevel, actor_holding, top_hit, use_item},
    };

    const FLOOR: BlockPos = BlockPos::new(0, 64, 0);

    fn level() -> TestLevel {
        let mut level = TestLevel::new();
        level.set(FLOOR, BlockState(blocks::STONE));
        level
    }

    #[test]
    fn plain_block_goes_next_to_the_clicked_face() {
        let mut level = level();
        let outcome = use_item(&mut level, &actor_holding(items::DIRT), top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(FLOOR.above()), BlockState(blocks::DIRT));
    }

    #[test]
    fn replaceable_block_is_replaced_in_place() {
        let mut level = level();
        let grass = FLOOR.above();
        level.set(grass, BlockState(blocks::SHORT_GRASS));
        use_item(&mut level, &actor_holding(items::DIRT), top_hit(grass));
        assert_eq!(level.get(grass), BlockState(blocks::DIRT));
        assert!(level.get(grass.above()).is_air());
    }

    #[test]
    fn same_item_does_not_replace_its_own_block() {
        // 默认的 `canBeReplaced`：手上拿的就是这个方块的物品时不替换，放到相邻的一格。
        let mut level = level();
        let grass = FLOOR.above();
        level.set(grass, BlockState(blocks::SHORT_GRASS));
        use_item(
            &mut level,
            &actor_holding(items::SHORT_GRASS),
            top_hit(grass),
        );
        assert_eq!(level.get(grass), BlockState(blocks::SHORT_GRASS));
    }

    #[test]
    fn occupied_target_fails() {
        let mut level = level();
        level.set(FLOOR.above(), BlockState(blocks::STONE));
        let outcome = use_item(&mut level, &actor_holding(items::DIRT), top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Fail);
    }

    #[test]
    fn entities_in_the_way_block_solid_blocks_only() {
        let mut level = level();
        level.obstructed = true;
        let outcome = use_item(&mut level, &actor_holding(items::DIRT), top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Fail);
        assert!(level.get(FLOOR.above()).is_air());

        // 火把没有碰撞形状，不看实体。
        let outcome = use_item(&mut level, &actor_holding(items::TORCH), top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Success);
    }

    #[test]
    fn game_master_items_need_permissions_nobody_has() {
        let mut level = level();
        let outcome = use_item(
            &mut level,
            &actor_holding(items::COMMAND_BLOCK),
            top_hit(FLOOR),
        );
        assert_eq!(outcome.result, InteractionResult::Fail);
        assert!(level.get(FLOOR.above()).is_air());
    }

    #[test]
    fn other_items_do_nothing() {
        let mut level = level();
        let outcome = use_item(&mut level, &actor_holding(items::DIAMOND), top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Pass);
    }

    #[test]
    fn food_that_cannot_be_placed_is_eaten_instead() {
        let mut level = level();
        level.set(FLOOR.above(), BlockState(blocks::STONE));
        let outcome = use_item(&mut level, &actor_holding(items::CARROT), top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Consume);
    }

    #[test]
    fn lily_pad_ignores_block_clicks() {
        let mut level = level();
        let outcome = use_item(&mut level, &actor_holding(items::LILY_PAD), top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Pass);
    }

    #[test]
    fn hand_held_lily_pad_looks_for_a_water_source() {
        let mut level = TestLevel::new();
        let water = BlockPos::new(0, 63, 3);
        level.set(water, BlockState::WATER);
        let mut actor = actor_holding(items::LILY_PAD);
        actor.position = Vec3::new(0.5, 64.0, 3.5);
        actor.pitch = 90.0;
        let outcome = crate::testing::use_in_air(&mut level, &actor);
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(water.above()), BlockState(blocks::LILY_PAD));
    }

    /// 不真的放下去，直接看 `updatePlacementContext` 的结果。
    fn scaffolding_target(
        level: &mut TestLevel,
        hit: BlockHit,
        crouching: bool,
    ) -> Option<BlockPos> {
        let mut actor = actor_holding(items::SCAFFOLDING);
        actor.secondary_use = crouching;
        let mut ticks = BlockTicks::new();
        let world = World::new(level, &mut ticks);
        let ctx = PlaceContext::new(UseContext::new(&actor, Hand::Main, hit), &world);
        scaffolding_placement_context(&world, ctx).map(|ctx| ctx.clicked_pos())
    }

    #[test]
    fn scaffolding_grows_from_the_end_of_the_chain() {
        let mut level = level();
        let first = FLOOR.above();
        level.set(first, BlockState(blocks::SCAFFOLDING));

        // 点在顶面时朝玩家的方向长，玩家的 `yaw` 是 0，朝南。
        assert_eq!(
            scaffolding_target(&mut level, top_hit(FLOOR), false),
            Some(first.south())
        );
        // 这个方向上已经有脚手架时长在它后面。
        level.set(first.south(), BlockState(blocks::SCAFFOLDING));
        assert_eq!(
            scaffolding_target(&mut level, top_hit(FLOOR), false),
            Some(first.south().south())
        );

        // 点在旁边方块的侧面时往上长。
        level.set(first.west(), BlockState(blocks::STONE));
        let side = BlockHit {
            pos: first.west(),
            face: Direction::East,
            location: Vec3::new(0.0, 65.5, 0.5),
            inside: false,
        };
        assert_eq!(
            scaffolding_target(&mut level, side, false),
            Some(first.above())
        );
        // 蹲着时朝点击的面长。
        assert_eq!(
            scaffolding_target(&mut level, side, true),
            Some(first.east())
        );
    }

    #[test]
    fn veto_checks_the_far_end_of_a_scaffolding_chain() {
        let mut level = level();
        let first = FLOOR.above();
        let target = first.south().south();
        level.set(first, BlockState(blocks::SCAFFOLDING));
        level.set(first.south(), BlockState(blocks::SCAFFOLDING));
        level.set(target.below(), BlockState(blocks::STONE));
        let mut checked = None;
        let outcome = crate::use_item_on_with_placement_check(
            World::new(&mut level, &mut BlockTicks::new()),
            &actor_holding(items::SCAFFOLDING),
            Hand::Main,
            &top_hit(FLOOR),
            None,
            |_| true,
            |_, pos, state| {
                checked = Some((pos, state.block().name));
                false
            },
        );
        assert_eq!(checked, Some((target, "minecraft:scaffolding")));
        assert_eq!(outcome.result, InteractionResult::Fail);
        assert!(level.get(target).is_air());
        assert!(outcome.item_exchange.is_none());
    }

    #[test]
    fn veto_preserves_both_cells_of_a_double_high_plant() {
        let mut level = level();
        level.set(FLOOR, BlockState(blocks::DIRT));
        let lower = FLOOR.above();
        let upper = lower.above();
        level.set(upper, BlockState(blocks::SHORT_GRASS));
        let mut checked = false;
        let outcome = crate::use_item_on_with_placement_check(
            World::new(&mut level, &mut BlockTicks::new()),
            &actor_holding(items::SUNFLOWER),
            Hand::Main,
            &top_hit(FLOOR),
            None,
            |_| true,
            |world, pos, _| {
                assert_eq!(pos, lower);
                assert_eq!(world.block_state(upper), BlockState(blocks::SHORT_GRASS));
                checked = true;
                false
            },
        );
        assert!(checked);
        assert_eq!(outcome.result, InteractionResult::Fail);
        assert!(level.get(lower).is_air());
        assert_eq!(level.get(upper), BlockState(blocks::SHORT_GRASS));
    }

    #[test]
    fn scaffolding_stops_after_seven_blocks_sideways() {
        let mut level = level();
        let first = FLOOR.above();
        for distance in 0..=7 {
            level.set(
                first.relative_by(Direction::South, distance),
                BlockState(blocks::SCAFFOLDING),
            );
        }
        assert_eq!(scaffolding_target(&mut level, top_hit(FLOOR), false), None);
    }

    #[test]
    fn scaffolding_needs_support_within_reach() {
        let mut level = TestLevel::new();
        let actor = actor_holding(items::SCAFFOLDING);
        let wall = BlockPos::new(0, 64, 0);
        level.set(wall, BlockState(blocks::STONE));
        let outcome = use_item(
            &mut level,
            &actor,
            BlockHit {
                pos: wall,
                face: Direction::East,
                location: Vec3::new(1.0, 64.5, 0.5),
                inside: false,
            },
        );
        assert_eq!(outcome.result, InteractionResult::Fail);
    }

    /// `DoubleHighBlockItem.placeBlock` 的第一步，门紧接着把上半放进去，所以单独看它。
    fn cleared_above(above: BlockState) -> BlockState {
        let mut level = level();
        level.set(FLOOR.above(), above);
        let mut ticks = BlockTicks::new();
        clear_above(&mut World::new(&mut level, &mut ticks), FLOOR);
        level.get(FLOOR.above())
    }

    #[test]
    fn double_high_items_clear_the_block_above_first() {
        assert!(cleared_above(BlockState(blocks::SHORT_GRASS)).is_air());
    }

    #[test]
    fn double_high_items_keep_water_above() {
        let flowing = BlockState::WATER.with(crate::state::LEVEL, 3);
        assert_eq!(cleared_above(flowing), BlockState::WATER);
    }

    #[test]
    fn placing_reports_the_new_state_to_the_neighbours() {
        // 放下方块时邻居收到形状更新：含水台阶这条路径不改世界，这里只验证不会 panic。
        let mut level = level();
        let wet = BlockState(blocks::OAK_SLAB)
            .with(SLAB_TYPE, SlabType::Top)
            .with(WATERLOGGED, true);
        level.set(FLOOR.above().east(), wet);
        use_item(&mut level, &actor_holding(items::DIRT), top_hit(FLOOR));
        assert_eq!(level.get(FLOOR.above().east()), wet);
    }

    #[test]
    fn standing_items_skip_the_side_opposite_to_the_attachment() {
        // 悬挂告示牌贴在天花板上，脚下有方块也不能当支撑。
        let mut level = level();
        let outcome = use_item(
            &mut level,
            &actor_holding(items::OAK_HANGING_SIGN),
            top_hit(FLOOR),
        );
        assert_eq!(outcome.result, InteractionResult::Fail);
        assert!(level.get(FLOOR.above()).is_air());
    }
}
