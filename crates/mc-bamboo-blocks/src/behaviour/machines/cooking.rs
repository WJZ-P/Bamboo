//! 熔炉、高炉、烟熏炉的方块实体：`AbstractFurnaceBlockEntity` 和它的三个子类。
//!
//! ticker 逐行照官方 `serverTick`：燃料、烹饪进度、`lit` 方块状态和配方统计都在这里。
//! 取走结果 / 方块被挖掉时按 `AbstractFurnaceBlockEntity.awardUsedRecipesAndPopExperience`
//! 生成经验球；`createExperience` 的 `nextFloat` 和 `ExperienceOrb.award` 每次迭代的
//! `nextInt(40)` 一个都不能少。
//!
//! 数据槽（`ContainerData`）给菜单读，顺序是剩余燃烧时间、总燃烧时间、
//! 烹饪进度、总烹饪时间。

use std::any::Any;

use mc_bamboo_core::{BlockPos, Vec3};
use mc_bamboo_data::{BlockClass, CookingKind, Recipe, RecipeKind, RecipeType, items};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;
use mc_bamboo_recipes::{
    FuelStation, RecipeHandle, RecipeSource, assemble, cooking_fuel, crafting_remainder,
    max_stack_size, same_item_same_components,
};

use crate::{
    block_entity::{BlockEntity, block_entity_clock, drop_item_stack},
    state::{BlockState, LIT},
    world::World,
};

/// 原料格。
pub const SLOT_INPUT: usize = 0;
/// 燃料格。
pub const SLOT_FUEL: usize = 1;
/// 结果格。
pub const SLOT_RESULT: usize = 2;
/// 熔炉系列的格数。
pub const SLOTS: usize = 3;
/// 数据槽个数，官方 `NUM_DATA_VALUES`。
pub const NUM_DATA_VALUES: usize = 4;
/// 找不到配方时的烹饪时间，官方 `BURN_TIME_STANDARD`。
const BURN_TIME_STANDARD: i32 = 200;
/// 没在烧时每刻回落的进度，官方 `BURN_COOL_SPEED`。
const BURN_COOL_SPEED: i32 = 2;
/// `Container.getMaxStackSize()` 的默认值。
const CONTAINER_STACK_LIMIT: i32 = 99;

/// `AbstractFurnaceBlockEntity`。
///
/// 官方有三个子类，区别只在 `RecipeType` 和默认名字；这里用 [`CookingKind`] 区分。
pub struct FurnaceEntity {
    pos: BlockPos,
    kind: CookingKind,
    /// 三格内容，下标见 [`SLOT_INPUT`]、[`SLOT_FUEL`]、[`SLOT_RESULT`]。
    items: [ItemStack; SLOTS],
    lit_time_remaining: i32,
    lit_total_time: i32,
    cooking_timer: i32,
    cooking_total_time: i32,
    speed_multiplier: f32,
    /// 官方 `recipesUsed`：配方 ID 和做过的次数。
    recipes_used: Vec<(std::borrow::Cow<'static, str>, i32)>,
    /// 官方 `quickCheck` 缓存的上一份配方。
    recipes: RecipeSource,
    last_recipe: Option<RecipeHandle>,
    /// 一段没有可见事件的安静刻：`since` 之后每刻只按 `lit_step` / `cook_step`
    /// 线性推进两个数值，直到 `wake_at` 那一刻必须真跑 `server_tick`。
    sleep: Option<Sleep>,
    /// 上一次真跑时岛上有人监听「开始烧一件」；有人听时进度为零的下一刻不能睡过去。
    ///
    /// Whether the island listened for item starts at the last real tick; if so the tick
    /// after zero progress must not be slept through.
    start_heard: bool,
}

/// 熔炉安静刻的线性公式。数值在 `since` 那一刻已经是真跑完的值。
///
/// `cook_step` 为 -2 时按官方 `Mth.clamp(timer - 2 * steps, 0, cooking_total_time)` 算。
#[derive(Clone, Copy)]
struct Sleep {
    since: i64,
    wake_at: i64,
    lit_step: i32,
    cook_step: i32,
}

impl FurnaceEntity {
    /// 新建一个空熔炉。`kind` 决定查哪种烹饪配方。
    pub fn new(pos: BlockPos, kind: CookingKind) -> Self {
        Self {
            pos,
            kind,
            items: std::array::from_fn(|_| ItemStack::empty()),
            lit_time_remaining: 0,
            lit_total_time: 0,
            cooking_timer: 0,
            cooking_total_time: 0,
            speed_multiplier: 1.0,
            recipes_used: Vec::new(),
            recipes: Default::default(),
            last_recipe: None,
            sleep: None,
            start_heard: false,
        }
    }

    /// 方块类对应的烹饪种类，不是熔炉系列时是 `None`。
    pub fn kind_of(class: BlockClass) -> Option<CookingKind> {
        match class {
            BlockClass::FurnaceBlock => Some(CookingKind::Smelting),
            BlockClass::BlastFurnaceBlock => Some(CookingKind::Blasting),
            BlockClass::SmokerBlock => Some(CookingKind::Smoking),
            _ => None,
        }
    }

    /// 官方 `getContainerSize`。
    pub const fn slots(&self) -> usize {
        SLOTS
    }

    /// `getItem(slot)`。
    pub fn item(&self, slot: usize) -> &ItemStack {
        &self.items[slot]
    }

    /// 全部内容，给菜单复制用。
    pub fn items(&self) -> &[ItemStack; SLOTS] {
        &self.items
    }

    /// 官方 `ContainerData.get`：`0` 剩余燃烧时间、`1` 总燃烧时间、
    /// `2` 烹饪进度、`3` 总烹饪时间。
    pub fn data(&self, id: usize) -> i32 {
        let (lit, timer, total) = self.values_at(block_entity_clock());
        match id {
            0 => lit,
            1 => self.lit_total_time,
            2 => timer,
            3 => total,
            _ => 0,
        }
    }

    /// 把安静刻的线性推进按公式算到 `now`，不改实体本身。
    /// 只用于 `&self` 的只读访问；到点那一刻的值由真正跑 `server_tick` 给出。
    fn values_at(&self, now: i64) -> (i32, i32, i32) {
        let Some(sleep) = self.sleep else {
            return (
                self.lit_time_remaining,
                self.cooking_timer,
                self.cooking_total_time,
            );
        };
        // 读发生在方块实体阶段之后，官方在 `now` 这一刻也跑过一次，所以要把
        // `now` 的线性增量算进去。到点那一刻会先真跑 `server_tick` 再重新登记，
        // 因此读路径不会看到 `now >= wake_at` 的旧睡眠。
        let steps = now - sleep.since;
        if steps <= 0 {
            return (
                self.lit_time_remaining,
                self.cooking_timer,
                self.cooking_total_time,
            );
        }
        let steps = i32::try_from(steps).unwrap_or(i32::MAX);
        let lit = self
            .lit_time_remaining
            .saturating_add(sleep.lit_step.saturating_mul(steps));
        let timer = if sleep.cook_step < 0 {
            self.cooking_timer
                .saturating_sub((-sleep.cook_step).saturating_mul(steps))
                .clamp(0, self.cooking_total_time)
        } else {
            self.cooking_timer
                .saturating_add(sleep.cook_step.saturating_mul(steps))
                .clamp(0, self.cooking_total_time)
        };
        (lit, timer, self.cooking_total_time)
    }

    /// 菜单读到的全部数据槽，官方 `AbstractFurnaceMenu.addDataSlots`。
    pub fn data_values(&self) -> [i32; NUM_DATA_VALUES] {
        std::array::from_fn(|id| self.data(id))
    }

    /// 录制层要看到的、数据槽之外的内部状态：配方缓存和配方统计。
    pub fn recipe_facts(&self) -> (Option<&str>, Vec<(&str, i32)>) {
        (
            self.last_recipe.as_ref().map(|recipe| recipe.get().id),
            self.recipes_used
                .iter()
                .map(|(k, v)| (k.as_ref(), *v))
                .collect(),
        )
    }

    /// 存档读回时直接写官方的五个数值槽，不重算配方缓存。
    pub fn set_archive_values<S: Into<std::borrow::Cow<'static, str>>>(
        &mut self,
        speed: f32,
        recipes_used: Vec<(S, i32)>,
    ) {
        self.materialize(block_entity_clock().saturating_sub(1));
        self.speed_multiplier = speed;
        self.recipes_used = recipes_used
            .into_iter()
            .map(|(k, v)| (k.into(), v))
            .collect();
        self.last_recipe = None;
    }

    /// 存档 `RecipesUsed` 的配方名和次数。
    pub fn speed_multiplier(&self) -> f32 {
        self.speed_multiplier
    }

    /// 官方 `ContainerData.set`。存档回读和菜单写数据槽都走这里，不经过 `setItem`。
    ///
    /// Vanilla `ContainerData.set`. Loading and menu data writes use this and do not go through `setItem`.
    pub fn set_data(&mut self, id: usize, value: i32) {
        self.materialize(block_entity_clock().saturating_sub(1));
        match id {
            0 => self.lit_time_remaining = value,
            1 => self.lit_total_time = value,
            2 => self.cooking_timer = value,
            3 => self.cooking_total_time = value,
            _ => {}
        }
    }

    /// 官方 `setItem`：写一格，数量按 `getMaxStackSize(stack)` 截断，
    /// 也就是 `min(99, 物品自身的上限)`。
    ///
    /// 原料格换了内容时重算总烹饪时间并把进度归零。菜单点击也走这里。
    pub fn set_item(&mut self, slot: usize, stack: ItemStack) {
        self.materialize(block_entity_clock().saturating_sub(1));
        let old = self.items[slot].clone();
        let same = !stack.is_empty() && same_item_same_components(&old, &stack);
        let mut stack = stack;
        let limit = CONTAINER_STACK_LIMIT.min(max_stack_size(&stack));
        if stack.count > limit {
            stack.count = limit;
        }
        self.items[slot] = stack;
        if slot == SLOT_INPUT && !same {
            self.cooking_total_time = self.total_cook_time();
            self.cooking_timer = 0;
        }
    }

    /// 不经过 `setItem` 的写回。`removeItem` 和原地改数量不重算烹饪时间。
    ///
    /// Writes a slot without `setItem`. `removeItem` and in-place count edits do not recompute cook time.
    pub fn write_item(&mut self, slot: usize, stack: ItemStack) {
        self.materialize(block_entity_clock().saturating_sub(1));
        self.items[slot] = if stack.is_empty() {
            ItemStack::empty()
        } else {
            stack
        };
    }

    /// 官方 `Container.removeItem`：拿走一格里的几个。它不经过 `setItem`。
    pub fn remove_item(&mut self, slot: usize, amount: i32) -> ItemStack {
        self.materialize(block_entity_clock().saturating_sub(1));
        let current = &self.items[slot];
        if current.is_empty() || amount <= 0 {
            return ItemStack::empty();
        }
        let count = amount.min(current.count);
        let mut taken = current.clone();
        taken.count = count;
        self.items[slot].count -= count;
        if self.items[slot].count <= 0 {
            self.items[slot] = ItemStack::empty();
        }
        taken
    }

    /// 官方 `canPlaceItem`。
    pub fn can_place_item(&self, slot: usize, stack: &ItemStack) -> bool {
        crate::machine_container::furnace_can_place(&self.items, slot, stack)
    }

    fn recipe_type(&self) -> RecipeType {
        match self.kind {
            CookingKind::Smelting => RecipeType::Smelting,
            CookingKind::Blasting => RecipeType::Blasting,
            CookingKind::Smoking => RecipeType::Smoking,
            CookingKind::Campfire => RecipeType::CampfireCooking,
        }
    }

    /// 官方 `RecipeManager.CachedCheck.getRecipeFor`：先试上一份配方，再按注册表顺序找。
    fn recipe_for(&mut self, stack: &ItemStack) -> Option<RecipeHandle> {
        let recipe = self
            .recipes
            .find(self.recipe_type(), stack, self.last_recipe.as_ref());
        if let Some(recipe) = &recipe {
            self.last_recipe = Some(recipe.clone());
        }
        recipe
    }

    /// 这台炉子是哪种方块；燃料数值按它的掉落上下文求（内置的 `FAST_FURNACE` 谓词对高炉
    /// 和烟熏炉为真）。
    ///
    /// Which block this furnace is; fuel numbers are evaluated in its loot context (the
    /// built-in `FAST_FURNACE` predicate holds for blast furnaces and smokers).
    fn station(&self) -> FuelStation {
        match self.kind {
            CookingKind::Blasting => FuelStation::BlastFurnace,
            CookingKind::Smoking => FuelStation::Smoker,
            CookingKind::Smelting | CookingKind::Campfire => FuelStation::Furnace,
        }
    }

    /// 世界方块事件里的炉子种类。 / The station reported to world block events.
    fn cook_station(&self) -> crate::block_hooks::CookStation {
        use crate::block_hooks::CookStation;
        match self.kind {
            CookingKind::Smelting => CookStation::Furnace,
            CookingKind::Blasting => CookStation::BlastFurnace,
            CookingKind::Smoking => CookStation::Smoker,
            CookingKind::Campfire => CookStation::Campfire,
        }
    }

    /// 官方 `getTotalCookTime(recipe, entity)`。
    fn cook_time_of(&self, recipe: &Recipe) -> i32 {
        let time = match recipe.kind {
            RecipeKind::Cooking { time, .. } => time,
            _ => BURN_TIME_STANDARD,
        };
        if self.speed_multiplier > 0.0 {
            (time as f32 / self.speed_multiplier).ceil() as i32
        } else {
            time
        }
    }

    /// 官方 `getTotalCookTime(level, entity)`：原料格没有配方时是 200。
    ///
    /// 它走的是 `quickCheck`，所以也会更新缓存。
    fn total_cook_time(&mut self) -> i32 {
        let input = self.items[SLOT_INPUT].clone();
        self.recipe_for(&input)
            .map_or(BURN_TIME_STANDARD, |recipe| self.cook_time_of(recipe.get()))
    }

    /// 官方 `canBurn`。
    fn can_burn(&self, burn_result: &ItemStack) -> bool {
        let result = &self.items[SLOT_RESULT];
        if result.is_empty() {
            return true;
        }
        if !same_item_same_components(result, burn_result) {
            return false;
        }
        let result_count = result.count + burn_result.count;
        let max_result_count = CONTAINER_STACK_LIMIT.min(max_stack_size(burn_result));
        result_count <= max_result_count
    }

    /// 官方 `consumeFuel`。燃料的余料放不下时官方丢在地上，掉落要取世界随机数。
    fn consume_fuel(&mut self, world: &mut World) {
        let fuel_item = self.items[SLOT_FUEL].clone();
        let remainder = crafting_remainder(&fuel_item);
        self.items[SLOT_FUEL].count -= 1;
        if self.items[SLOT_FUEL].count <= 0 {
            self.items[SLOT_FUEL] = ItemStack::empty();
        }
        if let Some(remainder) = remainder {
            if self.items[SLOT_FUEL].is_empty() {
                self.items[SLOT_FUEL] = remainder;
            } else {
                drop_item_stack(world, self.pos, &remainder);
            }
        }
    }

    /// 官方 `burn`：产物进结果格，湿海绵配空桶变成水桶，最后消耗一个原料。
    fn burn(&mut self, burn_result: &ItemStack) {
        if self.items[SLOT_RESULT].is_empty() {
            self.items[SLOT_RESULT] = burn_result.clone();
        } else {
            self.items[SLOT_RESULT].count += burn_result.count;
        }
        if self.items[SLOT_INPUT].item == items::WET_SPONGE
            && !self.items[SLOT_FUEL].is_empty()
            && self.items[SLOT_FUEL].item == items::BUCKET
        {
            self.items[SLOT_FUEL] = ItemStack::new(items::WATER_BUCKET, 1);
        }
        self.items[SLOT_INPUT].count -= 1;
        if self.items[SLOT_INPUT].count <= 0 {
            self.items[SLOT_INPUT] = ItemStack::empty();
        }
    }

    /// 官方 `setRecipeUsed`：记一次配方统计。
    fn set_recipe_used(&mut self, recipe: &RecipeHandle) {
        if let Some((_, count)) = self
            .recipes_used
            .iter_mut()
            .find(|(id, _)| *id == recipe.get().id)
        {
            *count += 1;
        } else {
            self.recipes_used.push((recipe.key(), 1));
        }
    }

    /// 官方 `getRecipesToAwardAndPopExperience`：每条统计过的配方给经验，返回这些配方的 ID，
    /// 取出成品时玩家照它解锁配方、触发 `recipe_crafted`。统计随后清空（取出成品时是
    /// `awardUsedRecipesAndPopExperience` 末尾的 `clear`，方块被挖掉时方块实体也没了）。
    /// `position` 是官方传进来的球生成位置：取出成品时用玩家位置，方块被挖掉时用方块中心。
    ///
    /// Official `getRecipesToAwardAndPopExperience`: each used recipe grants
    /// experience; returns those recipe ids, which the player unlocks and fires
    /// `recipe_crafted` for when taking the result. The counts are then cleared (the `clear`
    /// at the end of `awardUsedRecipesAndPopExperience` on a take; on a break the block
    /// entity is gone anyway). `position` is where vanilla spawns the orbs: the player's
    /// position when taking the result, the block centre when the furnace breaks.
    ///
    /// `player` 是取出成品的玩家。有人监听世界方块事件（Paper 的 `FurnaceExtractEvent`）时，
    /// 照 Paper 先把每条配方的经验（含小数那次 `nextFloat`）加总，交给监听方改，再按改后的
    /// 总量一次生成经验球；没人听时逐条生成，随机数顺序和官方一样。
    ///
    /// `player` is the taking player. With world block listeners, as in Paper, each recipe's
    /// experience (with its fractional `nextFloat`) is summed, offered to listeners, and the
    /// edited total spawns once; unheard, each recipe spawns in vanilla's random order.
    pub fn award_experience(
        &mut self,
        world: &mut World,
        position: Vec3,
        player: Option<crate::entity::EntityUid>,
    ) -> Vec<std::borrow::Cow<'static, str>> {
        self.materialize(block_entity_clock().saturating_sub(1));
        let used = std::mem::take(&mut self.recipes_used);
        let mut awarded = Vec::with_capacity(used.len());
        let pooled = player.filter(|_| world.watches(crate::block_hooks::EXTRACT));
        let mut total = 0_i32;
        for (id, count) in used {
            let Some(recipe) = self.recipes.manager().recipe(&id) else {
                continue;
            };
            let RecipeKind::Cooking { experience, .. } = recipe.kind else {
                continue;
            };
            awarded.push(id);
            let reward = experience_reward(world, count, experience);
            if pooled.is_some() {
                total = total.saturating_add(reward);
            } else {
                crate::entity::award(world, position, reward);
            }
        }
        if let Some(player) = pooled {
            world.adjust_extract(player, self.pos, self.cook_station(), &mut total);
            crate::entity::award(world, position, total);
        }
        awarded
    }

    /// 官方 `serverTick`。
    pub fn server_tick(&mut self, world: &mut World) {
        let now = block_entity_clock();
        self.materialize(now.saturating_sub(1));
        self.sleep = None;
        self.start_heard = world.watches(crate::block_hooks::COOK_START);
        // 官方 `serverTick` 的 `changed`：只有燃料、成品或 `lit` 变了才 `setChanged`。
        //
        // Vanilla `serverTick`'s `changed`: `setChanged` runs only when fuel, the result, or `lit` changes.
        let mut changed = false;
        let was_lit;
        let mut is_lit;
        if self.lit_time_remaining > 0 {
            was_lit = true;
            self.lit_time_remaining -= 1;
            is_lit = self.lit_time_remaining > 0;
        } else {
            was_lit = false;
            is_lit = false;
        }

        let fuel = self.items[SLOT_FUEL].clone();
        let ingredient = self.items[SLOT_INPUT].clone();
        let has_ingredient = !ingredient.is_empty();
        let has_fuel = !fuel.is_empty();
        if is_lit || has_fuel && has_ingredient {
            if has_ingredient {
                let recipe = self.recipe_for(&ingredient);
                if let Some(recipe) = recipe {
                    let burn_result = assemble(recipe.get(), std::slice::from_ref(&ingredient))
                        .filter(|stack| !stack.is_empty());
                    if let Some(burn_result) = burn_result
                        && self.can_burn(&burn_result)
                    {
                        if !is_lit {
                            let station = self.station();
                            let (mut new_lit_time, new_speed) = self
                                .recipes
                                .fuel_numbers()
                                .and_then(|_| {
                                    world.level().workstation_fuel(
                                        self,
                                        &self.items,
                                        &fuel,
                                        station,
                                    )
                                })
                                .or_else(|| cooking_fuel(&self.recipes, &fuel, station))
                                .unwrap_or((0, 1.0));
                            // 世界方块事件（Paper 的 `FurnaceBurnEvent`）：监听方可以改燃烧刻数，
                            // 拒绝或改成零时不烧这个燃料。
                            // Listeners may edit the burn ticks; a veto or zero keeps the fuel.
                            if new_lit_time > 0
                                && world.vetoes_fuel(
                                    self.pos,
                                    fuel.item,
                                    self.cook_station(),
                                    &mut new_lit_time,
                                )
                            {
                                new_lit_time = 0;
                            }
                            self.lit_time_remaining = new_lit_time;
                            self.lit_total_time = new_lit_time;
                            self.speed_multiplier = new_speed;
                            if self.cooking_total_time > 0
                                && self.cooking_timer < self.cooking_total_time
                            {
                                let ratio =
                                    self.cooking_timer as f32 / self.cooking_total_time as f32;
                                self.cooking_total_time = self.cook_time_of(recipe.get());
                                self.cooking_timer =
                                    (ratio * self.cooking_total_time as f32).ceil() as i32;
                            }
                            if new_lit_time > 0 {
                                self.consume_fuel(world);
                                is_lit = true;
                                changed = true;
                            }
                        }

                        if is_lit {
                            // 开始烧这一件（进度从零起步）之前，世界方块事件（Paper 的
                            // `FurnaceStartSmeltEvent`）可以改总刻数；没人听时只测一位。
                            //
                            // Starting an item from zero progress, listeners may edit the
                            // total ticks; unheard this costs one bit test.
                            if self.cooking_timer == 0 {
                                world.adjust_cook_start(
                                    self.pos,
                                    self.cook_station(),
                                    ingredient.item,
                                    &mut self.cooking_total_time,
                                );
                            }
                            self.cooking_timer += 1;
                            if self.cooking_timer >= self.cooking_total_time {
                                self.cooking_timer = 0;
                                self.cooking_total_time = self.cook_time_of(recipe.get());
                                // 世界方块事件拒绝时这一件不出炉，进度照官方归零（Paper 同样）。
                                // A vetoed smelt keeps the ingredient; progress resets as in Paper.
                                if !world.vetoes_cook(
                                    self.pos,
                                    (self.cook_station(), 0),
                                    ingredient.item,
                                    &burn_result,
                                ) {
                                    self.burn(&burn_result);
                                    self.set_recipe_used(&recipe);
                                }
                                changed = true;
                            }
                        } else {
                            self.cooking_timer = 0;
                        }
                    } else {
                        self.cooking_timer = 0;
                    }
                }
                // 官方 `recipe == null` 时不改 `cookingTimer`。找不到配方就留着原来的进度。
                // Vanilla leaves `cookingTimer` unchanged when `recipe == null`.
            } else {
                self.cooking_timer = 0;
            }
        } else if self.cooking_timer > 0 {
            self.cooking_timer =
                (self.cooking_timer - BURN_COOL_SPEED).clamp(0, self.cooking_total_time);
        }

        if was_lit != is_lit {
            changed = true;
            let state = world.block_state(self.pos);
            // 官方无条件 `setBlockAndUpdate(pos, state.setValue(LIT, isLit))`。
            // `LevelChunk.setBlockState` 在新旧状态相同时直接返回 null，`Level.setBlock`
            // 随后也直接返回，不发任何更新；这里提前判一次和它等价。
            //
            // Vanilla calls `setBlockAndUpdate` unconditionally. `LevelChunk.setBlockState`
            // returns null when the state is unchanged, and `Level.setBlock` then returns
            // without any update, so this guard is equivalent.
            if state.get(LIT) != is_lit {
                world.set_block_and_update(self.pos, state.with(LIT, is_lit));
            }
        }

        // 官方 `setChanged(level, pos, state)`：燃料烧起来、烧完一格或者 `lit` 变了才通知比较器。
        // 只增加 `cookingTimer` 不算变化。
        //
        // Vanilla `setChanged(level, pos, state)` runs when fuel is consumed, a cook finishes,
        // or `lit` changes. Incrementing `cookingTimer` alone does not.
        if changed {
            crate::machine_container::mark_container_changed(world, self.pos);
        }
        let _ = now;
    }

    /// 一次 `server_tick` 之后，把安静刻的线性公式记下来。
    ///
    /// 官方 `serverTick` 的安静刻只有两种：点着火且有原料、有配方、结果格放得下时
    /// `litTimeRemaining` 每刻 -1、`cookingTimer` 每刻 +1；熄火且进度 > 0 时每刻 -2
    /// （clamp 到 0）。其余分支要么不改数值、要么会查配方/点火，都照常每刻跑。
    ///
    /// 到点取 `min(这一物品烧完, 燃料烧完)`。燃料烧完那刻若还有燃料/原料，官方会点火
    /// 消耗燃料（余料掉落取世界随机数）；没有就熄火改 `LIT` 方块状态。两种都必须在
    /// 原刻原位置真跑，所以日程不能跨过它。
    fn arm_sleep(&mut self, now: i64) {
        let has_input = !self.items[SLOT_INPUT].is_empty();
        let is_lit = self.lit_time_remaining > 0;
        self.sleep = None;

        if is_lit && has_input {
            // 查配方和结果格都不读世界，只用静态配方表和三格物品。
            let recipe = self.recipes.find(
                self.recipe_type(),
                &self.items[SLOT_INPUT],
                self.last_recipe.as_ref(),
            );
            let Some(recipe) = recipe else {
                return;
            };
            let burn_result = assemble(recipe.get(), std::slice::from_ref(&self.items[SLOT_INPUT]))
                .filter(|stack| !stack.is_empty());
            if !burn_result.is_some_and(|result| self.can_burn(&result)) {
                return;
            }
            // 有人监听时，进度为零的下一刻是「开始烧这一件」，要真跑一刻好问世界方块事件
            // （见 `server_tick`）；之后再睡。没人听时照常睡。
            //
            // With listeners, the next tick from zero progress starts an item and must really
            // run so the event can be asked; sleep afterwards. Unheard, sleep as before.
            if self.cooking_timer == 0 && self.start_heard {
                return;
            }
            let cook_left = i64::from((self.cooking_total_time - self.cooking_timer).max(1));
            let fuel_left = i64::from(self.lit_time_remaining.max(1));
            self.sleep = Some(Sleep {
                since: now,
                wake_at: now.saturating_add(cook_left.min(fuel_left)),
                lit_step: -1,
                cook_step: 1,
            });
            return;
        }

        if is_lit && !has_input {
            // 点着火但没有原料：官方每刻只把 `cookingTimer` 归零（已经是 0），
            // 燃料每刻 -1。到燃料烧完那刻才要真跑（可能点火或熄火）。
            self.sleep = Some(Sleep {
                since: now,
                wake_at: now.saturating_add(i64::from(self.lit_time_remaining.max(1))),
                lit_step: -1,
                cook_step: 0,
            });
            return;
        }

        if !is_lit && !has_input {
            // 熄火且没有原料：官方 `isLit || hasFuel && hasIngredient` 为假，只把进度
            // 每刻 -2（clamp 到 0）；燃料格有没有东西都不消耗。进度到 0 之后每刻
            // 仍跑一次但没有可见效果，睡到外部叫醒。
            self.sleep = Some(Sleep {
                since: now,
                wake_at: i64::MAX,
                lit_step: 0,
                cook_step: if self.cooking_timer > 0 {
                    -BURN_COOL_SPEED
                } else {
                    0
                },
            });
        }
    }
}

/// 官方 `AbstractFurnaceBlockEntity.createExperience` 的经验部分：
/// `reward = floor(amount * experience)`，小数部分按一次 `nextFloat` 决定要不要 +1。
/// 调用方随后 `ExperienceOrb.award(level, position, reward)` 拆成球。
///
/// The experience part of `createExperience`: the fractional part decides one extra point
/// via a single `nextFloat`; the caller then splits the reward into orbs.
fn experience_reward(world: &mut World, amount: i32, value: f32) -> i32 {
    let experience = amount as f32 * value;
    let floor = experience.floor();
    let mut reward = floor as i32;
    let fraction = experience - floor;
    if fraction != 0.0 && world.random().next_float() < fraction {
        reward += 1;
    }
    reward
}

impl BlockEntity for FurnaceEntity {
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

    /// 官方 `preRemoveSideEffects`：先按容器掉落三格，再把攒下的经验发掉。
    fn pre_remove_side_effects(&mut self, world: &mut World, _pos: BlockPos, _state: BlockState) {
        for stack in &self.items {
            drop_item_stack(world, self.pos, stack);
        }
        // 官方用 `Vec3.atCenterOf(pos)`，不是玩家位置。
        let center = Vec3::new(
            f64::from(self.pos.x) + 0.5,
            f64::from(self.pos.y) + 0.5,
            f64::from(self.pos.z) + 0.5,
        );
        let _ = self.award_experience(world, center, None);
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn sleep_from(&mut self, now: i64) -> Option<i64> {
        self.arm_sleep(now);
        self.sleep.map(|sleep| sleep.wake_at)
    }

    /// 把数值按公式算到「第 `tick` 刻结束时」，并结束这段睡眠。
    /// `server_tick` 在 `now` 这一刻真跑之前用 `now - 1`，好让这一刻的增量由
    /// `server_tick` 自己加；已经在游标前跑过的实体用 `now`。
    fn materialize(&mut self, tick: i64) {
        let Some(sleep) = self.sleep.take() else {
            return;
        };
        let steps = tick.min(sleep.wake_at.saturating_sub(1)) - sleep.since;
        if steps <= 0 {
            return;
        }
        let steps = i32::try_from(steps).unwrap_or(i32::MAX);
        self.lit_time_remaining = self
            .lit_time_remaining
            .saturating_add(sleep.lit_step.saturating_mul(steps))
            .max(0);
        if sleep.cook_step < 0 {
            self.cooking_timer = self
                .cooking_timer
                .saturating_sub((-sleep.cook_step).saturating_mul(steps))
                .clamp(0, self.cooking_total_time);
        } else {
            self.cooking_timer = self
                .cooking_timer
                .saturating_add(sleep.cook_step.saturating_mul(steps))
                .clamp(0, self.cooking_total_time);
        }
    }

    fn rebase(&mut self, delta: i64) {
        if let Some(sleep) = &mut self.sleep {
            sleep.since = crate::sleep_clock::rebase_instant(sleep.since, delta);
            sleep.wake_at = crate::sleep_clock::rebase_instant(sleep.wake_at, delta);
        }
    }

    fn resleep(&mut self, since: i64, wake_at: i64) {
        // 数值已经在装盒时按公式算到源表的最后一刻；目标表的时钟从这一刻起算。
        self.sleep = Some(Sleep {
            since,
            wake_at,
            lit_step: if self.lit_time_remaining > 0 { -1 } else { 0 },
            cook_step: if self.lit_time_remaining > 0 && !self.items[SLOT_INPUT].is_empty() {
                1
            } else if self.cooking_timer > 0 {
                -BURN_COOL_SPEED
            } else {
                0
            },
        });
    }

    fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
        use crate::archive::tag::put;
        let mut out = Vec::new();
        let (lit, timer, _) = self.values_at(block_entity_clock());
        put(&mut out, "cooking_time_spent", Tag::Int(timer));
        put(
            &mut out,
            "cooking_total_time",
            Tag::Int(self.cooking_total_time),
        );
        put(&mut out, "lit_time_remaining", Tag::Int(lit));
        put(&mut out, "lit_total_time", Tag::Int(self.lit_total_time));
        put(
            &mut out,
            "speed_multiplier",
            Tag::Float(self.speed_multiplier),
        );
        put(
            &mut out,
            "Items",
            crate::archive::block_entity::items_tag(self.items())?,
        );
        // 官方 RECIPES_USED_CODEC 是 unboundedMap(Recipe.KEY_CODEC, Codec.INT)，
        // 空映射也写 `{}`。
        let mut used = Vec::new();
        for (id, count) in &self.recipes_used {
            put(&mut used, id, Tag::Int(*count));
        }
        put(&mut out, "RecipesUsed", Tag::Compound(used));
        Ok(out)
    }
}
