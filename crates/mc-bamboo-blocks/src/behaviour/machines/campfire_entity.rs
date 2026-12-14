//! `CampfireBlockEntity`：四格营火烧炼。
//!
//! 点燃时 `cookTick` 推进进度，到时间就把结果按 `Containers.dropItemStack` 弹出。
//! 熄灭时 `cooldownTick` 每刻把进度减 2。客户端粒子那条 `particleTick` 不在服务端跑。
//! 物品实体没有，弹出的东西在取完随机数之后消失。
//!
//! `CampfireBlockEntity`: four campfire cooking slots.
//!
//! While lit, `cookTick` advances the progress and pops the result through `Containers.dropItemStack`.
//! While unlit, `cooldownTick` subtracts 2 from the progress. The client `particleTick` does not run
//! on the server. There is no item entity, so the popped stack vanishes after its random draws.

use std::any::Any;

use mc_bamboo_core::BlockPos;
use mc_bamboo_data::{RecipeKind, RecipeType, registries};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_recipes::{RecipeHandle, RecipeSource, assemble};

use crate::{
    block_entity::{BlockEntity, block_entity_clock, drop_item_stack},
    hopper::{quiet_set_changed, set_changed},
    level::Effect,
    sleep_clock::{Sleep, materialize as materialize_sleep, values_at},
    state::{BlockState, LIT},
    world::World,
};

/// 官方 `NUM_SLOTS`。
pub const SLOTS: usize = 4;
/// 官方 `BURN_COOL_SPEED`。
const BURN_COOL_SPEED: i32 = 2;

/// 营火方块实体。
///
/// The campfire block entity.
pub struct CampfireEntity {
    pos: BlockPos,
    items: [ItemStack; SLOTS],
    progress: [i32; SLOTS],
    cooking_time: [i32; SLOTS],
    /// `RecipeManager.CachedCheck` 记住的上一份配方。`placeFood` 不用它。
    ///
    /// The previous recipe remembered by `RecipeManager.CachedCheck`. `placeFood` does not use it.
    recipes: RecipeSource,
    last_recipe: Option<RecipeHandle>,
    /// 上一刻看到的方块状态。状态一变，官方就会换一个新的 `CachedCheck`。
    ///
    /// The block state seen last tick. Vanilla replaces the `CachedCheck` whenever the state changes.
    last_state: BlockState,
    /// 一段没有可见事件的安静刻：四格进度各自按 `cook_step` 线性推进。
    sleep: Option<Sleep>,
}

impl CampfireEntity {
    pub fn new(pos: BlockPos) -> Self {
        Self {
            pos,
            items: std::array::from_fn(|_| ItemStack::empty()),
            progress: [0; SLOTS],
            cooking_time: [0; SLOTS],
            recipes: Default::default(),
            last_recipe: None,
            last_state: BlockState(0),
            sleep: None,
        }
    }

    pub fn items(&self) -> &[ItemStack; SLOTS] {
        &self.items
    }

    /// 机器 oracle 的数据：四格进度，再四格总时间。
    ///
    /// Machine-oracle data: four progress values, then four total times.
    pub fn data_values(&self) -> [i32; SLOTS * 2] {
        let mut values = [0; SLOTS * 2];
        values[..SLOTS].copy_from_slice(&self.progress_at(block_entity_clock()));
        values[SLOTS..].copy_from_slice(&self.cooking_time);
        values
    }

    /// 按安静刻的公式算到 `now` 的四格进度，不改实体本身。
    fn progress_at(&self, now: i64) -> [i32; SLOTS] {
        values_at(
            self.sleep,
            self.progress,
            self.sleep_step(),
            self.sleep_total(),
            now,
        )
    }

    /// 当前安静刻每格每刻的增量：点燃 +1、熄灭 -2，空槽不动。
    /// `lit` 由睡眠期间不变的那份方块状态给出，不读世界。
    fn quiet_step(&self, lit: bool) -> [i32; SLOTS] {
        std::array::from_fn(|slot| {
            if self.items[slot].is_empty() {
                0
            } else if lit {
                1
            } else {
                -BURN_COOL_SPEED
            }
        })
    }

    /// 睡眠期间点着还是熄灭。装盒 / 读盘后没有日程，`last_state` 自己就是权威。
    fn sleep_step(&self) -> [i32; SLOTS] {
        self.quiet_step(self.last_state.try_get(LIT) == Some(true))
    }

    /// 睡眠期间每格的冷却上限；熄灭回落按官方 clamp 到 `[0, cooking_time]`。
    fn sleep_total(&self) -> [i32; SLOTS] {
        self.cooking_time
    }

    /// 四格进度各自离事件还有几刻。点燃时是「到总时间」，熄灭时是「退到 0」。
    fn wake_in(&self) -> i64 {
        let lit = self.last_state.try_get(LIT) == Some(true);
        let mut soonest = i64::MAX;
        for slot in 0..SLOTS {
            let left = if self.items[slot].is_empty() {
                continue;
            } else if lit {
                i64::from((self.cooking_time[slot] - self.progress[slot]).max(1))
            } else if self.progress[slot] > 0 {
                i64::from((self.progress[slot] + BURN_COOL_SPEED - 1) / BURN_COOL_SPEED)
            } else {
                continue;
            };
            soonest = soonest.min(left);
        }
        soonest
    }

    /// 外部写入、存档回读、装盒之前结束睡眠，数值按公式算到「第 `tick` 刻结束时」。
    fn materialize(&mut self, tick: i64) {
        let step = self.sleep_step();
        let total = self.sleep_total();
        materialize_sleep(&mut self.sleep, &mut self.progress, step, total, tick);
    }

    /// 录制层要看到的、数据槽之外的内部状态：配方缓存和上一刻的方块状态。
    pub fn recipe_facts(&self) -> (Option<&str>, u32) {
        (
            self.last_recipe.as_ref().map(|recipe| recipe.get().id),
            self.last_state.0,
        )
    }

    pub fn set_item(&mut self, slot: usize, stack: ItemStack) {
        self.materialize(block_entity_clock().saturating_sub(1));
        if let Some(stored) = self.items.get_mut(slot) {
            *stored = if stack.is_empty() {
                ItemStack::empty()
            } else {
                stack
            };
        }
    }

    pub fn set_data(&mut self, id: usize, value: i32) {
        self.materialize(block_entity_clock().saturating_sub(1));
        if id < SLOTS {
            self.progress[id] = value;
        } else if id < SLOTS * 2 {
            self.cooking_time[id - SLOTS] = value;
        }
    }

    /// 官方 `placeFood`。配方用 `getRecipeFor`，不走 cook tick 的缓存。
    ///
    /// 手上那一格的消耗由调用方处理。这里只留下一份数量为 1 的副本。
    ///
    /// Vanilla `placeFood`. The recipe comes from `getRecipeFor`, not the cook-tick cache.
    ///
    /// The caller consumes the held stack. This keeps a count-1 copy.
    /// `placeFood`：`source` 是放东西的实体，`BLOCK_CHANGE` 游戏事件以它为源。
    ///
    /// `placeFood`: `source` is the entity placing the food and the source of the
    /// `BLOCK_CHANGE` game event.
    pub fn place_food(
        &mut self,
        world: &mut World,
        stack: &ItemStack,
        source: Option<crate::entity::EntityUid>,
    ) -> bool {
        self.materialize(block_entity_clock().saturating_sub(1));
        if stack.is_empty() {
            return false;
        }
        let Some(slot) = self.items.iter().position(ItemStack::is_empty) else {
            return false;
        };
        let Some(recipe) = self.recipes.find(RecipeType::CampfireCooking, stack, None) else {
            return false;
        };
        let RecipeKind::Cooking { mut time, .. } = recipe.get().kind else {
            return false;
        };
        // 世界方块事件（Paper 的 `CampfireStartEvent`）可以改这一格的烹饪时长。
        // Listeners may edit this slot's cooking time.
        world.adjust_cook_start(
            self.pos,
            crate::block_hooks::CookStation::Campfire,
            stack.item,
            &mut time,
        );
        self.cooking_time[slot] = time;
        self.progress[slot] = 0;
        let mut placed = stack.clone();
        placed.count = 1;
        self.items[slot] = placed;
        // `gameEvent(BLOCK_CHANGE, pos, Context.of(entity, state))`，然后 `markUpdated`。
        // `gameEvent(BLOCK_CHANGE, pos, Context.of(entity, state))`, then `markUpdated`.
        let state = world.block_state(self.pos);
        world.game_event_at_block(
            crate::game_event::GameEvent::BlockChange,
            self.pos,
            source,
            Some(state),
        );
        world.push_effect(Effect::CampfireChanged { pos: self.pos });
        set_changed(world, self.pos);
        true
    }

    pub fn server_tick(&mut self, world: &mut World) {
        self.materialize(block_entity_clock().saturating_sub(1));
        let state = world.block_state(self.pos);
        // 官方的 ticker 包装先看 `BlockEntityType.isValid`。不是营火就不跑。
        // Vanilla's ticker wrapper checks `BlockEntityType.isValid` first and skips anything else.
        if state.block().block_entity_type != Some(registries::block_entity_type::CAMPFIRE) {
            return;
        }
        // `getTicker` 在方块状态变化时重做，里面新建一个 `CachedCheck`。
        // `getTicker` runs again when the block state changes and builds a new `CachedCheck`.
        if state != self.last_state {
            self.last_recipe = None;
            self.last_state = state;
        }
        if state.try_get(LIT) == Some(true) {
            self.cook(world);
        } else {
            self.cooldown(world);
        }
    }

    fn cook(&mut self, world: &mut World) {
        let mut occupied = false;
        let mut finished = false;
        for slot in 0..SLOTS {
            if self.items[slot].is_empty() {
                continue;
            }
            occupied = true;
            self.progress[slot] = self.progress[slot].wrapping_add(1);
            if self.progress[slot] < self.cooking_time[slot] {
                continue;
            }
            let result = self.cooked_result(slot);
            // 世界方块事件（Paper 的 `BlockCookEvent`）拒绝时这一格留着，下一刻再问。
            // A vetoed cook keeps the item; the next tick asks again.
            if world.vetoes_cook(
                self.pos,
                (crate::block_hooks::CookStation::Campfire, slot as u8),
                self.items[slot].item,
                &result,
            ) {
                continue;
            }
            // 功能开关没做。官方结果被关掉时会一直加进度、不弹出。
            // Item feature flags are not implemented. Vanilla keeps incrementing and does not pop
            // a result that `isItemEnabled` rejects.
            drop_item_stack(world, self.pos, &result);
            self.items[slot] = ItemStack::empty();
            // 每烤好一格 `sendBlockUpdated`（合到最后一次）再 `gameEvent(BLOCK_CHANGE,
            // Context.of(state))`，没有源实体。
            // Each finished slot calls `sendBlockUpdated` (merged into the last one) and then
            // `gameEvent(BLOCK_CHANGE, Context.of(state))` with no source entity.
            let state = world.block_state(self.pos);
            world.game_event_at_block(
                crate::game_event::GameEvent::BlockChange,
                self.pos,
                None,
                Some(state),
            );
            finished = true;
        }
        if finished {
            world.push_effect(Effect::CampfireChanged { pos: self.pos });
        }
        if occupied {
            // 营火没有比较器输出。`setChanged` 仍然通知旁边的比较器；
            // 没烤熟的那些刻物品不变，通知只是安静刻通知。
            // A campfire has no comparator output. `setChanged` still notifies neighbouring
            // comparators. On ticks without a finished item it is a quiet notification.
            quiet_set_changed(world, self.pos, !finished);
        }
    }

    fn cooked_result(&mut self, slot: usize) -> ItemStack {
        let input = &self.items[slot];
        let recipe = self.recipes.find(
            RecipeType::CampfireCooking,
            input,
            self.last_recipe.as_ref(),
        );
        let Some(recipe) = recipe else {
            return input.clone();
        };
        self.last_recipe = Some(recipe.clone());
        assemble(recipe.get(), std::slice::from_ref(input)).unwrap_or_else(|| input.clone())
    }

    fn cooldown(&mut self, world: &mut World) {
        let mut changed = false;
        for slot in 0..SLOTS {
            if self.progress[slot] > 0 {
                changed = true;
                let cooled = self.progress[slot] - BURN_COOL_SPEED;
                self.progress[slot] = cooled.clamp(0, self.cooking_time[slot]);
            }
        }
        if changed {
            // 冷却的物品一直没变，只是进度在退。
            quiet_set_changed(world, self.pos, true);
        }
    }
}

impl BlockEntity for CampfireEntity {
    fn bind_recipes(&mut self, recipes: &RecipeSource) -> bool {
        if &self.recipes == recipes {
            return false;
        }
        self.recipes = recipes.clone();
        self.last_recipe = self
            .last_recipe
            .as_ref()
            .and_then(|r| recipes.by_key(r.get().id));
        true
    }

    fn pos(&self) -> BlockPos {
        self.pos
    }

    fn tick(&mut self, world: &mut World) {
        self.server_tick(world);
    }

    /// 官方 `preRemoveSideEffects`：四格都走 `dropItemStack`，空格也取掉落点。
    ///
    /// Vanilla `preRemoveSideEffects`: all four slots go through `dropItemStack`, and an empty
    /// slot still draws the drop point.
    fn pre_remove_side_effects(&mut self, world: &mut World, pos: BlockPos, _state: BlockState) {
        for stack in &self.items {
            drop_item_stack(world, pos, stack);
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
        use crate::archive::tag::put;
        let progress = self.progress_at(block_entity_clock());
        let mut out = Vec::new();
        put(
            &mut out,
            "Items",
            crate::archive::block_entity::items_tag(self.items())?,
        );
        put(&mut out, "CookingTimes", Tag::IntArray(progress.to_vec()));
        put(
            &mut out,
            "CookingTotalTimes",
            Tag::IntArray(self.cooking_time.to_vec()),
        );
        Ok(out)
    }

    fn sleep_from(&mut self, now: i64) -> Option<i64> {
        // 熄灭/点燃由方块状态变化叫醒；进度全到 0 之后睡到外部叫醒。
        let left = self.wake_in();
        let wake_at = if left == i64::MAX {
            i64::MAX
        } else {
            now.saturating_add(left)
        };
        self.sleep = Some(Sleep::new(now, wake_at));
        Some(wake_at)
    }

    fn materialize(&mut self, tick: i64) {
        CampfireEntity::materialize(self, tick);
    }

    fn resleep(&mut self, since: i64, wake_at: i64) {
        // 装盒时数值已按公式算到源表的最后一刻；目标表从这一刻起算。
        self.sleep = Some(Sleep::new(since, wake_at));
    }

    fn rebase(&mut self, delta: i64) {
        if let Some(sleep) = &mut self.sleep {
            sleep.rebase(delta);
        }
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_core::Hand;
    use mc_bamboo_data::{blocks, items};
    use mc_bamboo_protocol::item::ItemStack;

    use super::*;
    use crate::{
        BlockTicks, InteractionResult, ItemExchange, LegacyRandom, LevelRandom, World,
        interact::use_item_on_with_stack,
        state::{BlockState, LIT},
        testing::{TestLevel, actor_holding, top_hit},
        world::UPDATE_ALL,
    };

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    fn lit_campfire(level: &mut TestLevel) {
        let mut ticks = BlockTicks::new();
        let mut world = World::new(level, &mut ticks);
        world.set_block(POS, BlockState(blocks::CAMPFIRE), UPDATE_ALL);
    }

    #[test]
    fn a_potato_lands_in_the_first_empty_slot_and_cooks_for_600() {
        let mut level = TestLevel::new();
        lit_campfire(&mut level);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        let placed = world
            .with_block_entity::<CampfireEntity, _>(POS, |entity, world| {
                entity.place_food(world, &ItemStack::new(items::POTATO, 3), None)
            })
            .expect("the placed campfire has an entity");
        assert!(placed);
        drop(world);
        let entity = level.block_entity::<CampfireEntity>(POS).unwrap();
        assert_eq!(entity.items[0].item, items::POTATO);
        assert_eq!(entity.items[0].count, 1);
        assert!(entity.items[1].is_empty());
        assert_eq!(entity.cooking_time[0], 600);
        assert_eq!(entity.progress[0], 0);
    }

    /// `placeFood` 以放东西的人为源、`cookTick` 每烤好一格无源，各发一次 `BLOCK_CHANGE`，
    /// 上下文都是营火的方块状态。
    ///
    /// `placeFood` (sourced by the placer) and each finished slot in `cookTick` (no source)
    /// emit `BLOCK_CHANGE` with the campfire's state as context.
    #[test]
    fn placing_and_finishing_food_emit_block_change() {
        use crate::{LevelTables, game_event::GameEvent};

        let mut level = TestLevel::new();
        lit_campfire(&mut level);
        LevelTables::game_event_listeners_mut(&mut level)
            .unwrap()
            .observed = Some(Vec::new());
        let campfire = level.get(POS);
        let mut ticks = BlockTicks::new();
        {
            let mut world = World::new(&mut level, &mut ticks);
            world.with_block_entity::<CampfireEntity, _>(POS, |entity, world| {
                assert!(entity.place_food(world, &ItemStack::new(items::POTATO, 1), Some(7)));
                entity.set_item(1, ItemStack::new(items::BEEF, 1));
                entity.set_data(0, 599);
                entity.set_data(1, 599);
                entity.set_data(4, 600);
                entity.set_data(5, 600);
            });
            world.tick_block_entities();
        }
        let observed: Vec<_> = LevelTables::game_event_listeners_mut(&mut level)
            .unwrap()
            .observed
            .take()
            .unwrap()
            .into_iter()
            .map(|(event, _, ctx)| (event, ctx.source_entity, ctx.affected_state))
            .collect();
        assert_eq!(
            observed,
            vec![
                (GameEvent::BlockChange, Some(7), Some(campfire)),
                (GameEvent::BlockChange, None, Some(campfire)),
                (GameEvent::BlockChange, None, Some(campfire)),
            ]
        );
    }

    /// `CampfireBlock.douse`：铲子灭火以玩家为源、进水灭火无源，各发一次不带方块状态的
    /// `BLOCK_CHANGE`；已经灭了的营火进水不发。
    ///
    /// `CampfireBlock.douse`: a shovel (sourced by the player) and water (no source) each emit
    /// one `BLOCK_CHANGE` without a block state; water into an unlit campfire emits nothing.
    #[test]
    fn dousing_emits_block_change() {
        use crate::{LevelTables, game_event::GameEvent};

        let observed = |level: &mut TestLevel| -> Vec<_> {
            LevelTables::game_event_listeners_mut(level)
                .unwrap()
                .observed
                .replace(Vec::new())
                .unwrap()
                .into_iter()
                .map(|(event, _, ctx)| (event, ctx.source_entity, ctx.affected_state))
                .collect()
        };
        let mut level = TestLevel::new();
        lit_campfire(&mut level);
        LevelTables::game_event_listeners_mut(&mut level)
            .unwrap()
            .observed = Some(Vec::new());
        let mut ticks = BlockTicks::new();
        let actor = actor_holding(items::IRON_SHOVEL);
        let outcome = use_item_on_with_stack(
            &mut level,
            &mut ticks,
            &actor,
            Hand::Main,
            &top_hit(POS),
            &ItemStack::new(items::IRON_SHOVEL, 1),
        );
        assert_eq!(outcome.result, InteractionResult::Success);
        assert!(!level.get(POS).get(LIT));
        let shovel: Vec<_> = observed(&mut level)
            .into_iter()
            .filter(|(event, ..)| *event == GameEvent::BlockChange)
            .collect();
        assert_eq!(
            shovel,
            vec![(GameEvent::BlockChange, Some(actor.uid), None)]
        );

        let water = BlockState(blocks::WATER).fluid();
        for (lit, expected) in [(true, 1), (false, 0)] {
            let state = BlockState(blocks::CAMPFIRE).with(LIT, lit);
            level.set(POS, state);
            {
                let mut world = World::new(&mut level, &mut ticks);
                assert!(state.place_liquid(&mut world, POS, water));
            }
            let events = observed(&mut level);
            assert_eq!(
                events
                    .iter()
                    .filter(|event| **event == (GameEvent::BlockChange, None, None))
                    .count(),
                expected,
                "lit {lit}: {events:?}"
            );
        }
    }

    #[test]
    fn a_finished_potato_draws_one_dropped_stack_and_clears_the_slot() {
        let mut level = TestLevel::new();
        level.random = LevelRandom::new(9);
        lit_campfire(&mut level);
        level.random = LevelRandom::new(9);
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.with_block_entity::<CampfireEntity, _>(POS, |entity, _| {
            entity.set_item(0, ItemStack::new(items::POTATO, 1));
            entity.set_data(0, 599);
            entity.set_data(4, 600);
        });
        world.tick_block_entities();
        drop(world);
        let entity = level.block_entity::<CampfireEntity>(POS).unwrap();
        assert!(entity.items[0].is_empty());
        assert_eq!(entity.progress[0], 600);
        let expected = LegacyRandom::new(9);
        for _ in 0..3 {
            expected.next_double();
        }
        let _ = expected.next_int(21) + 10;
        for _ in 0..6 {
            expected.next_double();
        }
        assert_eq!(level.random.source().seed(), expected.seed());
    }

    #[test]
    fn an_unlit_campfire_cools_by_two_without_drawing_random() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.set_block(
            POS,
            BlockState(blocks::CAMPFIRE).with(LIT, false),
            UPDATE_ALL,
        );
        level.random = LevelRandom::new(4);
        let before = level.random.source().seed();
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.with_block_entity::<CampfireEntity, _>(POS, |entity, _| {
            entity.set_item(0, ItemStack::new(items::POTATO, 1));
            entity.set_data(0, 3);
            entity.set_data(4, 600);
        });
        world.tick_block_entities();
        drop(world);
        let entity = level.block_entity::<CampfireEntity>(POS).unwrap();
        assert_eq!(entity.progress[0], 1);
        assert_eq!(entity.items[0].item, items::POTATO);
        assert_eq!(level.random.source().seed(), before);
    }

    #[test]
    fn using_a_potato_places_food_and_asks_to_shrink_the_hand() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::CAMPFIRE));
        let mut ticks = BlockTicks::new();
        let potato = ItemStack::new(items::POTATO, 2);
        let mut actor = actor_holding(items::POTATO);
        // 测试用的默认玩家是创造模式，不消耗手里的物品。
        // The default test actor is creative and does not consume the held item.
        actor.prevents_block_drops = false;
        let outcome = use_item_on_with_stack(
            &mut level,
            &mut ticks,
            &actor,
            Hand::Main,
            &top_hit(POS),
            &potato,
        );
        assert_eq!(outcome.result, InteractionResult::SuccessServer);
        assert_eq!(outcome.item_exchange, Some(ItemExchange::Shrink));
        let entity = level.block_entity::<CampfireEntity>(POS).unwrap();
        assert_eq!(entity.items[0].count, 1);
        assert_eq!(entity.cooking_time[0], 600);
    }
}
