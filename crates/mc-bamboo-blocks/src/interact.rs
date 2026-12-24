//! 这个 crate 的入口：玩家的动作和到期的计划刻，对应官方 `ServerPlayerGameMode` 的同名方法。
//!
//! 够距检查、序列号和发包由调用方处理。

use mc_bamboo_core::{BlockPos, Hand, Vec3};
use mc_bamboo_data::{BlockAncestor, items};
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    cache::RedstoneCache,
    cache_run::run_cached_trigger,
    context::{Actor, BlockHit, UseContext},
    fluid::{
        self,
        bucket::{self, Bucket},
    },
    item_exchange::ItemExchange,
    level::{Effect, Level},
    placement,
    state::BlockState,
    ticks::BlockTicks,
    world::World,
};

/// `InteractionResult`。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InteractionResult {
    /// `SUCCESS`：客户端已经预测了挥手。
    Success,
    /// `SUCCESS_SERVER`：客户端没有预测，服务端要发挥手动画。
    SuccessServer,
    /// `CONSUME`：吃掉这次点击，不挥手。
    Consume,
    /// `FAIL`。
    Fail,
    /// `PASS`。
    Pass,
    /// `TRY_WITH_EMPTY_HAND`：方块不认这个物品，官方接着当空手再试一次。
    TryEmptyHandInteraction,
}

impl InteractionResult {
    /// `consumesAction`。
    pub const fn consumes_action(self) -> bool {
        matches!(self, Self::Success | Self::SuccessServer | Self::Consume)
    }
}

/// 一次操作的结果。世界的变化已经通过 [`Level::write_block`] 写进去了。
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub result: InteractionResult,
    /// 这次点击走了方块的 `useWithoutItem`。容器就是在这里打开的，调用方要接着接线。
    pub used_without_item: bool,
    /// 结果成功时官方给手里的物品记 `ITEM_USED`：结果来自物品自己的 `useOn`（官方
    /// `ItemStack.useOn` 里的 `usedItem.useOn(context)`，不是方块的 `useItemOn` /
    /// `useWithoutItem`），或者来自 `BucketItem.use` / `BoatItem.use`。
    ///
    /// Official awards `ITEM_USED` for the held item when this result is a success: the
    /// result came from the item's own `useOn` (the `usedItem.useOn(context)` in official
    /// `ItemStack.useOn`, not the block's `useItemOn` / `useWithoutItem`), or from
    /// `BucketItem.use` / `BoatItem.use`.
    pub awards_item_used: bool,
    /// `BlockItem.place` 放下的那一格。调用方要把物品上的组件搬进这一格的方块实体，
    /// 见 [`World::placed_at`]。
    pub placed_at: Option<BlockPos>,
    /// 这次右键要换给玩家的物品。没有时是 `None`。
    ///
    /// The item this click hands back to the player, or `None` when the hand stays as it is.
    pub item_exchange: Option<ItemExchange>,
    /// 要从方块拿进物品栏的一堆。生存模式放不下的按 `Player.drop` 丢掉，创造模式清掉。
    ///
    /// A stack to add to the inventory. There is no item entity, so a remainder vanishes.
    pub gained: Option<mc_bamboo_protocol::item::ItemStack>,
    /// 结果来自官方 `BlockItem.useOn` 放不下之后的 `Item.use`：能吃的方块物品（胡萝卜、马铃薯、
    /// 浆果）开始被吃。游戏层据此 `startUsingItem`，`ITEM_INTERACT_START` 也在那里发。
    ///
    /// The result came from the `Item.use` official `BlockItem.useOn` falls back to when the
    /// block cannot be placed: an edible block item (carrot, potato, berries) starts being eaten.
    /// The game layer calls `startUsingItem` from this, and emits `ITEM_INTERACT_START` there.
    pub starts_using_item: bool,
    pub effects: Vec<Effect>,
}

/// `ServerPlayerGameMode.useItemOn` 里非旁观者的那一支。
///
/// 旁观者在游戏层单独处理：有菜单就打开，传送门发提示，其余直接放过，不会进到这里。
pub fn use_item_on(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    actor: &Actor,
    hand: Hand,
    hit: &BlockHit,
) -> Outcome {
    use_item_on_checked(level, ticks, actor, hand, hit, |_| true)
}

/// 和 [`use_item_on`] 一样，`may_use_on` 是官方 `ItemStack.useOn` 开头那道检查：
/// 冒险模式且不能建造时，手里的 `can_place_on` 必须匹配点到的方块。
///
/// 检查在方块自己的右键之后、物品的 `useOn` 之前，看的是点到的这一格**现在**的状态。
/// 返回 `false` 时不调用物品的 `useOn`，结果和官方一样是 [`InteractionResult::Pass`]。
pub fn use_item_on_checked(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    actor: &Actor,
    hand: Hand,
    hit: &BlockHit,
    may_use_on: impl FnOnce(BlockState) -> bool,
) -> Outcome {
    use_item_on_checked_with_stack(level, ticks, actor, hand, hit, None, may_use_on)
}

/// 和 [`use_item_on_checked`] 一样，另外带上这只手里的物品堆。
///
/// 炼药锅要看 `potion_contents`、`dyed_color` 和 `banner_patterns`。没传物品堆时按默认组件判断。
///
/// [`use_item_on_checked`] plus the stack in that hand.
///
/// Cauldrons read `potion_contents`, `dyed_color` and `banner_patterns`. Without a stack, those
/// checks use the item's default components.
pub fn use_item_on_checked_with_stack(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    actor: &Actor,
    hand: Hand,
    hit: &BlockHit,
    stack: Option<&ItemStack>,
    may_use_on: impl FnOnce(BlockState) -> bool,
) -> Outcome {
    use_item_on_with_placement_check(
        World::new(level, ticks),
        actor,
        hand,
        hit,
        stack,
        may_use_on,
        |_, _, _| true,
    )
}

/// 在方块物品写入前检查最终位置和状态，拒绝时保留已有方块和物品。
/// Check the resolved placement immediately before the first write; a veto preserves the item and blocks.
pub fn use_item_on_with_placement_check(
    mut world: World<'_>,
    actor: &Actor,
    hand: Hand,
    hit: &BlockHit,
    stack: Option<&ItemStack>,
    may_use_on: impl FnOnce(BlockState) -> bool,
    may_place: impl FnOnce(&mut World, BlockPos, BlockState) -> bool,
) -> Outcome {
    let (result, used_without_item, awards_item_used) =
        run_use_item_on(&mut world, actor, hand, *hit, stack, may_use_on, may_place);
    outcome_with_source(world, result, used_without_item, awards_item_used)
}

/// 玩家对方块用物品时即将进行的写入。 / Pending writes when a player uses an item on a block.
pub enum ItemOnWrite {
    /// 方块物品放置 / Placement by a block item.
    Place(BlockPos, BlockState),
    /// 炼药锅装桶或倒桶 / A cauldron bucket exchange.
    Bucket(bucket::BucketChange),
}

/// 在实际放置或炼药锅换桶前询问调用方。 / Check the resolved placement or cauldron exchange before writing.
pub fn use_item_on_with_checks(
    mut world: World<'_>,
    actor: &Actor,
    hand: Hand,
    hit: &BlockHit,
    stack: &ItemStack,
    may_use_on: impl FnOnce(BlockState) -> bool,
    mut check: impl FnMut(&mut World, ItemOnWrite) -> bool,
) -> Outcome {
    if !actor.secondary_use
        && matches!(
            stack.item,
            items::BUCKET | items::WATER_BUCKET | items::LAVA_BUCKET | items::POWDER_SNOW_BUCKET
        )
    {
        let state = world.block_state(hit.pos);
        if state.is_a(BlockAncestor::AbstractCauldronBlock) {
            let mut ctx = UseContext::new(actor, hand, *hit);
            ctx.item = stack.item;
            ctx.stack = Some(stack);
            if let Some(result) =
                crate::behaviour::misc::use_cauldron_bucket(state, &mut world, &ctx, |w, change| {
                    check(w, ItemOnWrite::Bucket(change))
                })
            {
                return outcome_with_source(world, result, false, false);
            }
        }
    }
    use_item_on_with_placement_check(
        world,
        actor,
        hand,
        hit,
        Some(stack),
        may_use_on,
        |w, pos, state| check(w, ItemOnWrite::Place(pos, state)),
    )
}

/// [`use_item_on`] 带上这只手里的物品堆。
///
/// [`use_item_on`] with the stack in that hand.
pub fn use_item_on_with_stack(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    actor: &Actor,
    hand: Hand,
    hit: &BlockHit,
    stack: &ItemStack,
) -> Outcome {
    use_item_on_checked_with_stack(level, ticks, actor, hand, hit, Some(stack), |_| true)
}

fn run_use_item_on(
    world: &mut World,
    actor: &Actor,
    hand: Hand,
    hit: BlockHit,
    stack: Option<&ItemStack>,
    may_use_on: impl FnOnce(BlockState) -> bool,
    may_place: impl FnOnce(&mut World, BlockPos, BlockState) -> bool,
) -> (InteractionResult, bool, bool) {
    let state = world.block_state(hit.pos);
    let mut ctx = UseContext::new(actor, hand, hit);
    ctx.stack = stack;
    // 空物品堆在官方就是空气，不覆盖调用方已经放好的物品 ID。
    // An empty stack is air in vanilla, so it does not replace the item id the caller set.
    if let Some(stack) = stack.filter(|stack| !stack.is_empty()) {
        ctx.item = stack.item;
    }
    let holds_something = actor.main_hand != items::AIR || actor.off_hand != items::AIR;
    if !(actor.secondary_use && holds_something)
        && let Some((result, used_without_item)) = use_block(state, world, &ctx)
    {
        return (result, used_without_item, false);
    }
    if ctx.hand_is_empty() {
        (InteractionResult::Pass, false, false)
    } else if may_use_on(world.block_state(hit.pos)) {
        (placement::use_on(world, &ctx, may_place), false, true)
    } else {
        (InteractionResult::Pass, false, false)
    }
}

/// 方块自己的右键。不消耗这次点击时返回 `None`，官方接着让物品试。
///
/// 第二个返回值表示结果来自 `useWithoutItem`。
fn use_block(
    state: BlockState,
    world: &mut World,
    ctx: &UseContext,
) -> Option<(InteractionResult, bool)> {
    let item_use = state.use_item_on(world, ctx);
    if item_use.consumes_action() {
        return Some((item_use, false));
    }
    if item_use == InteractionResult::TryEmptyHandInteraction && ctx.hand == Hand::Main {
        let hand_use = state.use_without_item(world, ctx);
        if hand_use.consumes_action() {
            return Some((hand_use, true));
        }
    }
    None
}

/// `ServerPlayerGameMode.useItem` 里和方块有关的部分：对着空气或者水用物品。
pub fn use_item(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    actor: &Actor,
    hand: Hand,
) -> Outcome {
    use_item_with_placement_check(World::new(level, ticks), actor, hand, None, |_, _, _| true)
}

/// 和 [`use_item`] 一样，另外带上这只手里的物品堆。生物桶要从 `bucket_entity_data`
/// 和物种组件里还原鱼。
///
/// [`use_item`] plus the stack in that hand. A mob bucket restores its fish from the
/// `bucket_entity_data` and species components.
pub fn use_item_with_stack(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    actor: &Actor,
    hand: Hand,
    stack: &ItemStack,
) -> Outcome {
    use_item_with_placement_check(
        World::new(level, ticks),
        actor,
        hand,
        Some(stack),
        |_, _, _| true,
    )
}

/// 对空气用物品时，在实际放置的第一次写入前检查目标。
/// Check the resolved target before the first write when using an item in air.
pub fn use_item_with_placement_check(
    mut world: World<'_>,
    actor: &Actor,
    hand: Hand,
    stack: Option<&ItemStack>,
    may_place: impl FnOnce(&mut World, BlockPos, BlockState) -> bool,
) -> Outcome {
    let held = actor.item_in(hand);
    let awards = awards_item_used_in_air(held);
    let result = if crate::entity::boat::entity_type_for_item(held).is_some() {
        crate::item_use::boat::use_in_air(&mut world, actor, hand, stack)
    } else {
        match Bucket::of(held) {
            Some(bucket) => bucket::use_bucket(
                &mut world,
                actor,
                hand,
                bucket,
                stack,
                None::<bucket::BucketCheck>,
            ),
            None => use_other_in_air(&mut world, actor, hand, stack, may_place),
        }
    };
    outcome_with_source(world, result, false, awards)
}

/// 对使用中的桶在实际目标就绪后、任何写入或音效之前作检查。
/// Check a bucket at its resolved target before any writes or sounds.
pub fn use_bucket_with_check(
    mut world: World<'_>,
    actor: &Actor,
    hand: Hand,
    bucket: Bucket,
    stack: Option<&ItemStack>,
    check: impl FnOnce(&mut World, bucket::BucketChange) -> bool,
) -> Outcome {
    let result = bucket::use_bucket(&mut world, actor, hand, bucket, stack, Some(check));
    outcome_with_source(world, result, false, true)
}

/// 船和桶以外对着空气用的物品：玻璃瓶（`BottleItem.use`）、刷怪蛋（`SpawnEggItem.use`），
/// 其余是睡莲这类 `PlaceOnWaterBlockItem.use`。
///
/// Items other than boats and buckets used in the air: the glass bottle
/// (`BottleItem.use`), spawn eggs (`SpawnEggItem.use`), and otherwise
/// `PlaceOnWaterBlockItem.use` such as the lily pad.
fn use_other_in_air(
    world: &mut World,
    actor: &Actor,
    hand: Hand,
    stack: Option<&ItemStack>,
    may_place: impl FnOnce(&mut World, BlockPos, BlockState) -> bool,
) -> InteractionResult {
    crate::item_use::bottle::use_in_air(world, actor, hand)
        .or_else(|| crate::item_use::spawn_egg::use_in_air(world, actor, hand, stack))
        .unwrap_or_else(|| placement::use_in_air(world, actor, hand, may_place))
}

/// 对着空气用物品时，成功会记 `ITEM_USED` 的是船、桶、玻璃瓶和刷怪蛋（`BoatItem.use`、
/// `BucketItem.use`、`BottleItem.turnBottleIntoItem`、`SpawnEggItem.use`）。睡莲这类
/// `PlaceOnWaterBlockItem.use` 直接调 `BlockItem.useOn`，不经过 `ItemStack.useOn`。
///
/// Of the items used in the air, boats, buckets, glass bottles and spawn eggs award
/// `ITEM_USED` on success (`BoatItem.use`, `BucketItem.use`,
/// `BottleItem.turnBottleIntoItem`, `SpawnEggItem.use`). `PlaceOnWaterBlockItem.use` such
/// as the lily pad calls `BlockItem.useOn` directly and never reaches `ItemStack.useOn`.
fn awards_item_used_in_air(held: i32) -> bool {
    crate::entity::boat::entity_type_for_item(held).is_some()
        || Bucket::of(held).is_some()
        || held == mc_bamboo_data::items::GLASS_BOTTLE
        || crate::dispense::is_spawn_egg(held)
}

/// `state.attack(level, pos, player)`：生存模式开始挖时打的那一下。
///
/// 红石矿会亮起来、龙蛋会传送、音符盒会响，别的方块什么也不做。
/// 官方的 `Player.attack` 还管实体，这里只有方块的这一半。
pub fn attack(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    actor: &Actor,
    pos: BlockPos,
) -> Outcome {
    let mut world = World::new(level, ticks);
    let state = world.block_state(pos);
    state.attack(&mut world, pos, actor);
    outcome_from(world, InteractionResult::Pass, false)
}

/// `ServerPlayerGameMode.destroyBlock` 里 `canDestroyBlock` 之后的部分。
///
/// 调试棒的 `canDestroyBlock` 恒返回假，方块不会被挖掉。`GameMasterBlock` 只有
/// `canUseGameMasterBlocks` 为真才挖得动。
///
/// The part of `ServerPlayerGameMode.destroyBlock` after `canDestroyBlock`.
///
/// A debug stick's `canDestroyBlock` always returns false, so the block stays.
/// A `GameMasterBlock` breaks only when `canUseGameMasterBlocks` is true.
pub fn destroy_block(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    actor: &Actor,
    pos: BlockPos,
) -> Outcome {
    let mut world = World::new(level, ticks);
    let state = world.block_state(pos);
    // `DebugStickItem.canDestroyBlock` 对任何玩家都返回 false。左键改属性在游戏层做。
    //
    // `DebugStickItem.canDestroyBlock` returns false for every player. The left-click
    // property change happens in the game layer.
    if actor.main_hand == items::DEBUG_STICK {
        return outcome_from(world, InteractionResult::Fail, false);
    }
    // `ServerPlayerGameMode.destroyBlock`：`GameMasterBlock` 且没有权限时发一次方块更新并返回 false。
    //
    // `ServerPlayerGameMode.destroyBlock` sends a block update and returns false for a
    // `GameMasterBlock` when the player lacks permission.
    if state.is_a(BlockAncestor::GameMasterBlock) && !actor.can_use_game_master_blocks {
        return outcome_from(world, InteractionResult::Fail, false);
    }
    // 官方 `ShulkerBoxBlock.playerWillDestroy` 在挖之前 `unpackLootTable(player)`。
    // 破坏别的容器时 `preRemoveSideEffects` 也会读内容，这里一并解包，顺序一致。
    // Vanilla `ShulkerBoxBlock.playerWillDestroy` unpacks the table before mining;
    // other containers unpack when `preRemoveSideEffects` reads their contents.
    world.unpack_container_loot(pos);
    // 官方 `ShulkerBoxBlock.playerWillDestroy`：创造模式（preventsBlockDrops）挖非空
    // 潜影盒时，不走战利品表，直接掉出 `new ItemStack(block)` 加上
    // `BlockEntity.collectComponents()`，位置是方块中心、拾取延迟 10。
    // Vanilla `ShulkerBoxBlock.playerWillDestroy`: in creative mode a non-empty
    // shulker box drops the block item with the block entity's components.
    if actor.prevents_block_drops
        && state.is_a(BlockAncestor::ShulkerBoxBlock)
        && let Some(stack) = world.creative_container_drop(pos, state.block().item)
    {
        world.spawn_at_location(
            Vec3::new(
                f64::from(pos.x) + 0.5,
                f64::from(pos.y) + 0.5,
                f64::from(pos.z) + 0.5,
            ),
            stack,
        );
    }
    // `Block.playerWillDestroy`：`#guarded_by_piglins`（金块、金矿、箱子之类）被挖时，
    // 附近闲逛的猪灵记恨这名玩家（不要求视线）。
    // `Block.playerWillDestroy`: mining a `#guarded_by_piglins` block (gold blocks and
    // ores, chests and the like) angers nearby idle piglins (no line of sight needed).
    if state.is_tagged(mc_bamboo_data::tags::block_tags::GUARDED_BY_PIGLINS) {
        crate::entity::mob::piglin_ai::anger_nearby_piglins(&mut world, actor.uid, false);
    }
    let state = state.player_will_destroy(&mut world, pos, actor);
    if world.remove_block(pos) {
        state.destroy(&mut world, pos);
    }
    // `Block.dropResources` 先看 `GameRules.BLOCK_DROPS`，再看创造模式的 `preventsBlockDrops`。
    // 掉落物由游戏层的 `block_drops` 按战利品表生成；这里只保留这个判断，不取随机数。
    //
    // `Block.dropResources` checks `GameRules.BLOCK_DROPS`, then creative `preventsBlockDrops`.
    // The game layer spawns the drops from loot tables; this step draws no random numbers.
    let _allow_drops =
        crate::block_drops_allowed(world.block_game_rules(), actor.prevents_block_drops);
    // `preventsBlockDrops`（创造模式）在 `mineBlock` 之前返回。剪刀和普通工具都在这里扣耐久。
    //
    // `preventsBlockDrops` (creative) returns before `mineBlock`. Shears and other tools spend durability here.
    if !actor.prevents_block_drops {
        crate::durability::mine_block(&world, state);
    }
    outcome_from(world, InteractionResult::Success, false)
}

/// 一刻里的世界，`now` 是这一刻的 `gameTime`。
///
/// 和官方 `ServerLevel.tick` 一样按顺序跑：到期的方块刻、到期的流体刻、方块事件、方块实体。
/// 实体刻不在这里。官方的方块 oracle 不 tick 实体，游戏循环另外调 [`run_entity_tick`]。
///
/// Scheduled block ticks, fluid ticks, block events, then block entities, matching
/// that part of `ServerLevel.tick`. Entity ticks are separate: the block oracle does
/// not tick entities, and the game loop calls [`run_entity_tick`] on its own.
pub fn run_scheduled_ticks(level: &mut dyn Level, ticks: &mut BlockTicks, now: i64) -> Outcome {
    let can_tick = |chunk| level.chunk_ticks_blocks(chunk);
    ticks.collect_due(now, &can_tick);
    let mut world = World::in_world_tick(level, ticks);
    run_block_ticks(&mut world);
    run_fluid_ticks(&mut world, true);
    world.run_block_events();
    world.end_handling_tick();
    world.tick_block_entities();
    outcome_from(world, InteractionResult::Pass, false)
}

/// [`run_scheduled_ticks`] 的带缓存版本。现有入口零改动转发到 `cache = None`。
pub fn run_scheduled_ticks_with_cache(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    now: i64,
    cache: Option<&mut RedstoneCache>,
) -> Outcome {
    let Some(cache) = cache else {
        return run_scheduled_ticks(level, ticks, now);
    };
    // 所有触发点都停着且还没过冷却时，连 `Recording` 包装都不套。
    if cache.dormant(now) {
        return run_scheduled_ticks(level, ticks, now);
    }
    let can_tick = |chunk| level.chunk_ticks_blocks(chunk);
    ticks.collect_due(now, &can_tick);
    let effects;
    {
        let mut recorder = crate::recording::Recording::for_cache(&mut *level);
        recorder.set_tick(now);
        // 缓存驱动默认不记账，只有确认划算的触发点才临时打开。
        recorder.set_record_mode(crate::level::RecordMode::Off);
        let mut world = World::in_world_tick(&mut recorder, ticks);
        run_block_ticks_cached::<false>(&mut world, cache, now);
        // 流体刻不进第一版缓存；保持 Off，避免为它付记账开销。
        world.set_record_mode(crate::level::RecordMode::Off);
        world.collect_due_fluids();
        while let Some((pos, fluid)) = world.ticks_mut().next_fluid_due() {
            fluid::tick(&mut world, pos, fluid);
        }
        run_block_events_cached(&mut world, cache, now);
        effects = world.drain_effects();
    }
    let mut effects = effects;
    // 方块实体 tick 走带缓存的驱动：活塞门动画的每一次 ticker 都能命中。
    {
        let mut recorder = crate::recording::Recording::for_cache(level);
        recorder.set_tick(now);
        recorder.set_record_mode(crate::level::RecordMode::Off);
        let mut world = World::new(&mut recorder, ticks);
        world.tick_block_entities_cached(cache, now);
        effects.extend(world.drain_effects());
    }
    Outcome {
        result: InteractionResult::Pass,
        used_without_item: false,
        awards_item_used: false,
        placed_at: None,
        item_exchange: None,
        gained: None,
        starts_using_item: false,
        effects,
    }
}

/// 游戏循环按官方顺序分几段调用，每段各自带缓存。方块计划刻和流体刻这一段。
pub fn run_due_ticks_with_cache(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    now: i64,
    cache: Option<&mut RedstoneCache>,
) -> Outcome {
    let Some(cache) = cache else {
        return run_due_ticks(level, ticks, now);
    };
    if cache.dormant(now) {
        return run_due_ticks(level, ticks, now);
    }
    let can_tick = |chunk| level.chunk_ticks_blocks(chunk);
    ticks.collect_due(now, &can_tick);
    due_ticks_cached::<false>(level, ticks, now, cache).0
}

/// 游戏循环方块事件这一段，带缓存。
pub fn run_block_event_phase_with_cache(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    cache: Option<&mut RedstoneCache>,
    now: i64,
) -> Outcome {
    let Some(cache) = cache else {
        return run_block_event_phase(level, ticks);
    };
    if cache.dormant(now) {
        return run_block_event_phase(level, ticks);
    }
    let mut recorder = crate::recording::Recording::for_cache(level);
    recorder.set_tick(now);
    recorder.set_record_mode(crate::level::RecordMode::Off);
    let mut world = World::in_world_tick(&mut recorder, ticks);
    run_block_events_cached(&mut world, cache, now);
    outcome_from(world, InteractionResult::Pass, false)
}

/// 冻结世界里仍要模拟的玩家载具。
/// Simulate the vehicles that carry players in a frozen level.
pub fn run_player_vehicle_ticks(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    roots: Vec<i32>,
) -> Outcome {
    let mut world = World::new(level, ticks);
    world.tick_player_vehicles(roots);
    finish(world, InteractionResult::Pass)
}

/// 到期的方块计划刻，带缓存的驱动循环。`STOP` 为真时碰到命令方块那一条就停下交回
/// （已出队），它不进缓存触发，见 [`run_due_ticks_until_command`]。
///
/// The cached driver loop for due block ticks. With `STOP`, it stops at a command block's
/// tick and hands it back (already dequeued) outside any cache trigger, see
/// [`run_due_ticks_until_command`].
fn run_block_ticks_cached<const STOP: bool>(
    world: &mut World,
    cache: &mut RedstoneCache,
    now: i64,
) -> Option<CommandBlockTick> {
    while let Some((pos, block)) = world.ticks_mut().next_due() {
        if STOP && let Some(state) = command_block_due(world, pos, block) {
            return Some(CommandBlockTick { pos, state });
        }
        let trigger = crate::level::Trigger::ScheduledTick { pos, kind: block };
        run_cached_trigger(world, cache, trigger, now, Default::default(), |world| {
            let state = world.block_state(pos);
            if state.block_id() == block {
                state.tick(world, pos);
            }
        });
    }
    None
}

/// `ServerLevel.tickBlock` 的前半：排刻的是命令方块、这一格现在还是那个方块时给出状态。
/// 先比方块 ID，不是命令方块的刻不多读一次方块。
///
/// The first half of `ServerLevel.tickBlock`: the state when the tick was scheduled for a
/// command block and the cell still holds that block. The block id is compared first, so other
/// ticks do not read the cell an extra time.
fn command_block_due(world: &World, pos: BlockPos, block: usize) -> Option<BlockState> {
    if !CommandBlockIds::get().contains(block) {
        return None;
    }
    let state = world.block_state(pos);
    (state.block_id() == block).then_some(state)
}

/// 三种命令方块的方块 ID，计划刻队列里存的就是它。
///
/// The block ids of the three command blocks, as stored in the tick queue.
#[derive(Clone, Copy)]
struct CommandBlockIds([usize; 3]);

impl CommandBlockIds {
    fn get() -> Self {
        static IDS: std::sync::OnceLock<CommandBlockIds> = std::sync::OnceLock::new();
        *IDS.get_or_init(|| {
            Self(
                [
                    mc_bamboo_data::blocks::COMMAND_BLOCK,
                    mc_bamboo_data::blocks::REPEATING_COMMAND_BLOCK,
                    mc_bamboo_data::blocks::CHAIN_COMMAND_BLOCK,
                ]
                .map(|state| BlockState(state).block_id()),
            )
        })
    }

    fn contains(self, block: usize) -> bool {
        self.0.contains(&block)
    }
}

/// 计划刻驱动交回的命令方块刻：这一条已经出队，`state` 是这一格现在的状态（官方
/// `ServerLevel.tickBlock` 已经确认它还是排刻的那个方块）。调用方照 `CommandBlock.tick` 跑它。
///
/// A command block tick handed back by the tick driver: already dequeued, with `state` the
/// cell's current state (official `ServerLevel.tickBlock` has checked it is still the scheduled
/// block). The caller runs it as `CommandBlock.tick`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandBlockTick {
    pub pos: BlockPos,
    pub state: BlockState,
}

/// 方块事件阶段，带缓存的驱动循环。
fn run_block_events_cached(world: &mut World, cache: &mut RedstoneCache, now: i64) {
    let mut reschedule = Vec::new();
    while let Some(event) = world.pop_block_event() {
        if !world.chunk_ticks_blocks(event.pos.chunk()) {
            reschedule.push(event);
            continue;
        }
        let state = world.block_state(event.pos);
        if state.block_id() != event.block {
            continue;
        }
        let trigger = crate::level::Trigger::BlockEvent {
            pos: event.pos,
            kind: event.block,
            param_a: event.param_a,
            param_b: event.param_b,
        };
        run_cached_trigger(world, cache, trigger, now, Default::default(), |world| {
            let state = world.block_state(event.pos);
            if state.trigger_event(world, event.pos, event.param_a, event.param_b) {
                world.push_effect(crate::level::Effect::BlockEvent {
                    pos: event.pos,
                    block: event.block,
                    param_a: event.param_a,
                    param_b: event.param_b,
                });
            }
        });
    }
    world.reschedule_block_events(reschedule);
}

/// [`run_due_ticks`] / [`run_due_ticks_with_cache`] 的分段版，给要当场执行命令方块的游戏层用：
/// 收这一刻到期的方块计划刻，按顺序跑，碰到命令方块那一条就停下交回（官方 `CommandBlock.tick`
/// 要跑整条命令，方块层碰不到命令框架）。调用方跑完它再调 [`resume_due_ticks`]，直到不再交回；
/// 最后一段把流体刻也跑掉。
///
/// 到期列表里没有命令方块时直接走原来的整段（同一个 `World`，不逐条检查），和
/// [`run_due_ticks`] / [`run_due_ticks_with_cache`] 逐位相同、一样快。`cache` 有并且不在休眠时
/// 走带缓存的驱动，命令方块那一条不进缓存触发。
///
/// The segmented form of [`run_due_ticks`] / [`run_due_ticks_with_cache`] for a game layer that
/// runs command blocks on the spot: collect this tick's due block ticks, run them in order and
/// stop at a command block's tick, handing it back (official `CommandBlock.tick` runs a whole
/// command the block layer cannot reach). The caller runs it and calls [`resume_due_ticks`]
/// until nothing is handed back; the last segment also runs the fluid ticks.
///
/// With no command block among the due ticks this is the original single pass (one `World`, no
/// per-tick check), identical to and as fast as [`run_due_ticks`] / [`run_due_ticks_with_cache`].
/// With a cache that is not dormant the cached driver runs, and the command block tick stays
/// outside any cache trigger.
pub fn run_due_ticks_until_command(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    now: i64,
    cache: Option<&mut RedstoneCache>,
) -> (Outcome, Option<CommandBlockTick>) {
    let can_tick = |chunk| level.chunk_ticks_blocks(chunk);
    ticks.collect_due(now, &can_tick);
    resume_due_ticks(level, ticks, now, cache)
}

/// 交回的命令方块刻跑完以后，接着跑这一刻剩下的方块计划刻，见 [`run_due_ticks_until_command`]。
///
/// After a handed-back command block tick has run, continue with the rest of this tick's
/// block ticks, see [`run_due_ticks_until_command`].
pub fn resume_due_ticks(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    now: i64,
    cache: Option<&mut RedstoneCache>,
) -> (Outcome, Option<CommandBlockTick>) {
    let ids = CommandBlockIds::get();
    let commands_due = ticks.due_blocks_any(|block| ids.contains(block));
    if commands_due {
        ticks.remember_ran();
    } else {
        ticks.forget_ran();
    }
    let done = match cache.and_then(|cache| (!cache.dormant(now)).then_some(cache)) {
        Some(cache) if commands_due => due_ticks_cached::<true>(level, ticks, now, cache),
        Some(cache) => due_ticks_cached::<false>(level, ticks, now, cache),
        None if commands_due => due_ticks::<true>(level, ticks),
        None => due_ticks::<false>(level, ticks),
    };
    if done.1.is_none() {
        ticks.forget_ran();
    }
    done
}

/// 取出的方块计划刻跑完（`STOP` 时碰到命令方块就停），然后收流体刻跑完。
///
/// Run the collected block ticks (stopping at a command block with `STOP`), then collect and
/// run the fluid ticks.
fn due_ticks<const STOP: bool>(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
) -> (Outcome, Option<CommandBlockTick>) {
    let mut world = World::in_world_tick(level, ticks);
    if let Some(stop) = run_block_ticks_until::<STOP>(&mut world) {
        return (
            outcome_from(world, InteractionResult::Pass, false),
            Some(stop),
        );
    }
    run_fluid_ticks(&mut world, true);
    (outcome_from(world, InteractionResult::Pass, false), None)
}

/// `traced`：要不要报触发的边界。 / `traced`: whether to report trigger boundaries.
fn run_fluid_ticks(world: &mut World, traced: bool) {
    world.collect_due_fluids();
    let Some(mut due) = world.ticks_mut().next_fluid_due() else {
        return;
    };
    world.causing(crate::block_hooks::Cause::Fluid, |world| {
        loop {
            let (pos, fluid) = due;
            if traced {
                world.begin_fluid_trigger(pos, fluid);
            }
            fluid::tick(world, pos, fluid);
            if traced {
                world.end_trigger();
            }
            let Some(next) = world.ticks_mut().next_fluid_due() else {
                break;
            };
            due = next;
        }
    });
}

/// [`due_ticks`] 的带缓存版本。
///
/// The cached form of [`due_ticks`].
fn due_ticks_cached<const STOP: bool>(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    now: i64,
    cache: &mut RedstoneCache,
) -> (Outcome, Option<CommandBlockTick>) {
    let mut recorder = crate::recording::Recording::for_cache(level);
    recorder.set_tick(now);
    // 缓存驱动默认不记账，只有确认划算的触发点才临时打开。
    recorder.set_record_mode(crate::level::RecordMode::Off);
    let mut world = World::in_world_tick(&mut recorder, ticks);
    if let Some(stop) = run_block_ticks_cached::<STOP>(&mut world, cache, now) {
        return (
            outcome_from(world, InteractionResult::Pass, false),
            Some(stop),
        );
    }
    // 流体刻不进第一版缓存；保持 Off，避免为它付记账开销。
    world.set_record_mode(crate::level::RecordMode::Off);
    run_fluid_ticks(&mut world, false);
    (outcome_from(world, InteractionResult::Pass, false), None)
}

/// `ServerLevel.tick` 开头的两段：到期的方块刻，然后到期的流体刻。`handlingTick` 为真。
///
/// 游戏循环按官方顺序分几步调用：[`run_due_ticks`]、随机刻（[`tick_chunk`](crate::tick_chunk)）、
/// [`run_block_event_phase`]、[`run_entity_tick`]、[`run_block_entity_tick`]。
/// [`run_scheduled_ticks`] 是去掉随机刻和实体的整段，给只关心方块的测试用。
///
/// The first two parts of `ServerLevel.tick`: due block ticks, then due fluid ticks, with
/// `handlingTick` set. The game loop calls the phases in vanilla order: [`run_due_ticks`], random
/// ticks ([`tick_chunk`](crate::tick_chunk)), [`run_block_event_phase`], [`run_entity_tick`], then
/// [`run_block_entity_tick`]. [`run_scheduled_ticks`] runs the whole thing without random ticks
/// and entities, for tests that only care about blocks.
pub fn run_due_ticks(level: &mut dyn Level, ticks: &mut BlockTicks, now: i64) -> Outcome {
    let can_tick = |chunk| level.chunk_ticks_blocks(chunk);
    ticks.collect_due(now, &can_tick);
    due_ticks::<false>(level, ticks).0
}

/// `ServerLevel.runBlockEvents`：在随机刻之后、实体之前，`handlingTick` 仍为真。
///
/// `ServerLevel.runBlockEvents`: after random ticks and before entities, while `handlingTick`
/// is still set.
pub fn run_block_event_phase(level: &mut dyn Level, ticks: &mut BlockTicks) -> Outcome {
    let mut world = World::in_world_tick(level, ticks);
    world.run_block_events();
    outcome_from(world, InteractionResult::Pass, false)
}

/// `Level.tickBlockEntities`：一刻的最后一段，在实体之后，`handlingTick` 已经放回假。
///
/// `Level.tickBlockEntities`: the last part of the tick, after entities, once `handlingTick`
/// is cleared.
pub fn run_block_entity_tick(level: &mut dyn Level, ticks: &mut BlockTicks) -> Outcome {
    let mut world = World::new(level, ticks);
    world.tick_block_entities();
    // `CrafterBlockEntity.serverTick` 也排在方块实体这一段。方块 oracle 的假世界不登记
    // 合成器的 ticker，settle 走的是 `run_scheduled_ticks`，所以只有这里会减倒计时。
    //
    // `CrafterBlockEntity.serverTick` runs in this phase too. The block oracle's fake level does
    // not register a crafter ticker, and its settle uses `run_scheduled_ticks`, so only this
    // phase decrements the countdown.
    crate::crafter::tick_crafting_clocks(&mut world);
    crate::block_container::tick_jukeboxes(&mut world);
    outcome_from(world, InteractionResult::Pass, false)
}

/// [`run_block_entity_tick`] 的带缓存版本，供游戏循环的方块实体 tick 段调用。
pub fn run_block_entity_tick_with_cache(
    level: &mut dyn Level,
    ticks: &mut BlockTicks,
    now: i64,
    cache: Option<&mut RedstoneCache>,
) -> Outcome {
    let Some(cache) = cache else {
        return run_block_entity_tick(level, ticks);
    };
    if cache.dormant(now) {
        return run_block_entity_tick(level, ticks);
    }
    let effects;
    {
        let mut recorder = crate::recording::Recording::for_cache(level);
        recorder.set_tick(now);
        recorder.set_record_mode(crate::level::RecordMode::Off);
        let mut world = World::new(&mut recorder, ticks);
        world.tick_block_entities_cached(cache, now);
        effects = world.drain_effects();
    }
    let mut world = World::new(level, ticks);
    crate::crafter::tick_crafting_clocks(&mut world);
    crate::block_container::tick_jukeboxes(&mut world);
    let mut effects = effects;
    effects.extend(world.drain_effects());
    Outcome {
        result: InteractionResult::Pass,
        used_without_item: false,
        awards_item_used: false,
        placed_at: None,
        item_exchange: None,
        gained: None,
        starts_using_item: false,
        effects,
    }
}

/// oracle 的 tick 题：官方的题在动作里直接调用这一格的 `state.tick`，还没进 `ServerLevel.tick`，
/// 所以只跑到期的方块刻，流体刻、方块事件和方块实体都留到后面的刻。
pub fn run_action_block_ticks(level: &mut dyn Level, ticks: &mut BlockTicks, now: i64) -> Outcome {
    let can_tick = |chunk| level.chunk_ticks_blocks(chunk);
    ticks.collect_due(now, &can_tick);
    let mut world = World::new(level, ticks);
    run_block_ticks(&mut world);
    outcome_from(world, InteractionResult::Pass, false)
}

/// `EntityTickList.forEach`：世界里的每个实体各走一个 tick。tick 期间生成的实体
/// 下一 tick 才开始动。
///
/// `EntityTickList.forEach`: each live entity ticks once. Entities spawned during
/// the tick wait until the next one.
pub fn run_entity_tick(level: &mut dyn Level, ticks: &mut BlockTicks) -> Outcome {
    let mut world = World::new(level, ticks);
    world.tick_entities();
    finish(world, InteractionResult::Pass)
}

/// 到期的方块计划刻，`ServerLevel.tick` 和 tick 题的动作都用这一段。
fn run_block_ticks(world: &mut World) {
    run_block_ticks_until::<false>(world);
}

/// 到期的方块计划刻。`STOP` 为真时碰到命令方块那一条就停下交回（已出队）。
///
/// Due block ticks. With `STOP`, stop at a command block's tick and hand it back (already
/// dequeued).
fn run_block_ticks_until<const STOP: bool>(world: &mut World) -> Option<CommandBlockTick> {
    while let Some((pos, block)) = world.ticks_mut().next_due() {
        if STOP && let Some(state) = command_block_due(world, pos, block) {
            return Some(CommandBlockTick { pos, state });
        }
        world.begin_scheduled_trigger(pos, block);
        let state = world.block_state(pos);
        if state.block_id() == block {
            state.tick(world, pos);
        }
        world.end_trigger();
    }
    None
}

pub(crate) fn finish(world: World, result: InteractionResult) -> Outcome {
    outcome_from(world, result, false)
}

/// 把这一次操作收成 [`Outcome`]。
///
/// Fold one operation into an [`Outcome`].
fn outcome_from(world: World, result: InteractionResult, used_without_item: bool) -> Outcome {
    outcome_with_source(world, result, used_without_item, false)
}

/// [`outcome_from`] 再记下结果是不是来自物品的 `useOn`。
///
/// [`outcome_from`] that also records whether the result came from the item's `useOn`.
fn outcome_with_source(
    world: World,
    result: InteractionResult,
    used_without_item: bool,
    awards_item_used: bool,
) -> Outcome {
    let placed_at = world.placed_at();
    let item_exchange = world.item_exchange().cloned();
    let gained = world.gained().cloned();
    let starts_using_item = world.starts_using_item();
    Outcome {
        result,
        used_without_item,
        awards_item_used,
        placed_at,
        item_exchange,
        gained,
        starts_using_item,
        effects: world.into_effects(),
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::{ChunkPos, Direction};
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{
        Behaviour,
        block_entity::BlockEvent,
        level::LevelSideState,
        testing::{TestLevel, actor_holding, break_block, top_hit, use_item as click},
    };

    const FLOOR: BlockPos = BlockPos::new(0, 64, 0);

    fn level() -> TestLevel {
        let mut level = TestLevel::new();
        level.set(FLOOR, BlockState(blocks::STONE));
        level
    }

    #[test]
    fn only_success_variants_consume_the_action() {
        assert!(InteractionResult::Success.consumes_action());
        assert!(InteractionResult::SuccessServer.consumes_action());
        assert!(InteractionResult::Consume.consumes_action());
        assert!(!InteractionResult::Fail.consumes_action());
        assert!(!InteractionResult::Pass.consumes_action());
        assert!(!InteractionResult::TryEmptyHandInteraction.consumes_action());
    }

    #[test]
    fn empty_hand_on_a_plain_block_passes() {
        let mut level = level();
        let outcome = click(&mut level, &actor_holding(items::AIR), top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Pass);
    }

    #[test]
    fn crouching_with_an_item_skips_the_block() {
        let mut level = level();
        let mut actor = actor_holding(items::DIRT);
        actor.secondary_use = true;
        let outcome = click(&mut level, &actor, top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Success);
        assert!(level.get(FLOOR.above()).is(blocks::DIRT));
    }

    #[test]
    fn using_a_chest_reports_the_empty_hand_path() {
        let mut level = level();
        level.set(FLOOR.above(), BlockState(blocks::CHEST).default_state());
        let outcome = click(
            &mut level,
            &actor_holding(items::AIR),
            top_hit(FLOOR.above()),
        );
        assert_eq!(outcome.result, InteractionResult::Success);
        assert!(outcome.used_without_item);
    }

    #[test]
    fn a_plain_block_with_an_empty_hand_does_not_use_the_empty_hand_path() {
        let mut level = level();
        let outcome = click(&mut level, &actor_holding(items::AIR), top_hit(FLOOR));
        assert_eq!(outcome.result, InteractionResult::Pass);
        assert!(!outcome.used_without_item);
    }

    #[test]
    fn breaking_leaves_the_fluid_behind() {
        let mut level = level();
        level.set(
            FLOOR.above(),
            BlockState(blocks::OAK_SLAB).with(crate::state::WATERLOGGED, true),
        );
        let outcome = break_block(&mut level, FLOOR.above());
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(FLOOR.above()), BlockState::WATER);
        assert_eq!(
            outcome.effects,
            [Effect::Destroyed {
                pos: FLOOR.above(),
                state: BlockState(blocks::OAK_SLAB).with(crate::state::WATERLOGGED, true),
                except_initiator: true,
            }]
        );
    }

    #[test]
    fn game_master_blocks_cannot_be_broken() {
        let mut level = level();
        level.set(FLOOR.above(), BlockState(blocks::COMMAND_BLOCK));
        let outcome = break_block(&mut level, FLOOR.above());
        assert_eq!(outcome.result, InteractionResult::Fail);
        assert!(level.get(FLOOR.above()).is(blocks::COMMAND_BLOCK));
        assert!(outcome.effects.is_empty());
    }

    #[test]
    fn ticks_run_only_when_the_block_is_still_there() {
        let mut level = level();
        let mut ticks = BlockTicks::new();
        let stone = BlockState(blocks::STONE);
        ticks.schedule(FLOOR, stone.block_id(), 1, crate::TickPriority::Normal);
        ticks.schedule(
            FLOOR.above(),
            stone.block_id(),
            1,
            crate::TickPriority::Normal,
        );
        // 默认的 `tick` 什么也不做，这里只验证到期后队列清空，换了方块也不会出错。
        let outcome = run_scheduled_ticks(&mut level, &mut ticks, 1);
        assert_eq!(outcome.result, InteractionResult::Pass);
        assert_eq!(ticks.pending().count(), 0);
    }

    /// 三个音符盒：两个在冻结的区块，一个能 tick。方块事件按官方顺序推迟到下一刻，
    /// 被推迟的彼此保持原顺序，并排在队列里已有事件的后面。
    #[test]
    fn frozen_block_events_are_rescheduled_in_order_after_the_round() {
        let mut level = TestLevel::new();
        let a = BlockPos::new(1, 64, 0);
        let b = BlockPos::new(2, 64, 0);
        let c = BlockPos::new(20, 64, 0);
        for pos in [a, b, c] {
            level.set(pos, BlockState(blocks::NOTE_BLOCK).default_state());
        }
        level.set_frozen(ChunkPos::new(0, 0), true);

        // 冻结区块里排两个事件，能 tick 的区块里排一个；一轮结束后推迟的两个按原顺序加回。
        {
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            for &(pos, param) in &[(a, 1), (c, 2), (b, 3)] {
                world.block_event(pos, BlockState(blocks::NOTE_BLOCK).block(), param, 0);
            }
            world.run_block_events();
            let effects = world.drain_effects();
            assert_eq!(
                effects.len(),
                2,
                "只有能 tick 的那一格发了声音和 BlockEvent 广播"
            );
            assert!(
                effects
                    .iter()
                    .any(|effect| matches!(effect, Effect::BlockEvent { pos, .. } if *pos == c))
            );
        }

        // 下一轮之前再排一个新事件（模拟本轮新产生的事件排在被推迟的后面）。
        {
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.block_event(c, BlockState(blocks::NOTE_BLOCK).block(), 4, 0);
        }
        level.set_frozen(ChunkPos::new(0, 0), false);
        {
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.run_block_events();
            let effects = world.drain_effects();
            let seen: Vec<_> = effects
                .iter()
                .filter_map(|effect| match effect {
                    Effect::BlockEvent { pos, param_a, .. } => Some((*pos, *param_a)),
                    _ => None,
                })
                .collect();
            // 官方：推迟的事件在这一轮末尾才 addAll 回队列，排在队列里已有事件的后面，
            // 彼此保持原顺序；下一刻三个事件按这个顺序执行。
            assert_eq!(seen, [(a, 1), (b, 3), (c, 4)]);
        }
    }

    /// 冻结区块的方块事件没被丢：下一刻解冻，全部事件按原顺序执行。
    #[test]
    fn frozen_block_events_run_on_the_next_tick_after_thaw() {
        let mut level = TestLevel::new();
        let pos = BlockPos::new(1, 64, 0);
        level.set(pos, BlockState(blocks::NOTE_BLOCK).default_state());
        level.set_frozen(ChunkPos::new(0, 0), true);
        {
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.block_event(pos, BlockState(blocks::NOTE_BLOCK).block(), 7, 0);
            world.run_block_events();
            assert!(world.drain_effects().is_empty());
            // 事件还在表里，下一刻再看。
        }
        level.set_frozen(ChunkPos::new(0, 0), false);
        {
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            world.run_block_events();
            assert!(
                world
                    .drain_effects()
                    .iter()
                    .any(|effect| matches!(effect, Effect::BlockEvent { param_a: 7, .. }))
            );
        }
    }

    /// `BlockEvents::reschedule` 和官方的 `LinkedHashSet.addAll` 一样：
    /// 这一轮里又排进来的同一项不会被重复，也不会丢。
    #[test]
    fn rescheduling_does_not_duplicate_an_event_queued_again_this_round() {
        let mut level = TestLevel::new();
        let event = BlockEvent {
            pos: BlockPos::new(1, 64, 0),
            block: 0,
            param_a: 1,
            param_b: 0,
        };
        level.reschedule_block_events(vec![event]);
        level.push_block_event(event);
        assert_eq!(level.pop_block_event(), Some(event));
        assert_eq!(level.pop_block_event(), None);
    }

    #[test]
    fn the_use_on_gate_sees_the_clicked_block_and_skips_the_item() {
        let mut level = level();
        let actor = actor_holding(items::DIRT);
        let seen = std::cell::Cell::new(None);
        let mut ticks = BlockTicks::new();
        let outcome = use_item_on_checked(
            &mut level,
            &mut ticks,
            &actor,
            Hand::Main,
            &top_hit(FLOOR),
            |state| {
                seen.set(Some(state));
                false
            },
        );
        // 官方 `ItemStack.useOn` 看的是点到的这一格。
        assert_eq!(seen.get(), Some(BlockState(blocks::STONE)));
        assert_eq!(outcome.result, InteractionResult::Pass);
        assert!(level.get(FLOOR.above()).is_air());

        let mut ticks = BlockTicks::new();
        let outcome = use_item_on_checked(
            &mut level,
            &mut ticks,
            &actor,
            Hand::Main,
            &top_hit(FLOOR),
            |_| true,
        );
        assert_eq!(outcome.result, InteractionResult::Success);
        assert_eq!(level.get(FLOOR.above()), BlockState(blocks::DIRT));
    }

    #[test]
    fn plain_defaults_are_the_official_ones() {
        let plain = crate::behaviour::Plain;
        let mut level = level();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let actor = actor_holding(items::STONE);
        let ctx = UseContext::new(&actor, Hand::Main, top_hit(FLOOR));
        let stone = BlockState(blocks::STONE);
        assert_eq!(
            plain.use_item_on(stone, &mut world, &ctx),
            InteractionResult::TryEmptyHandInteraction
        );
        assert_eq!(
            plain.use_without_item(stone, &mut world, &ctx),
            InteractionResult::Pass
        );
        assert!(plain.can_survive(stone, &world, FLOOR));
        assert_eq!(
            plain.update_shape(
                stone,
                &mut world,
                FLOOR,
                Direction::Up,
                FLOOR.above(),
                stone
            ),
            stone
        );
    }
}
