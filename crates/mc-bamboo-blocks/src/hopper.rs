//! 漏斗，官方 `HopperBlockEntity` 和它用的取放物品算法。
//!
//! 每刻把朝向那一格的容器塞一个物品，再从上面一格的容器吸一个，冷却 8 刻。
//! 堆肥桶没有物品栏，但是官方把它也当成容器，见 [`crate::composter`]。
//! 上面不是容器、也没有被完整方块挡住时，吸吸取盒里的物品实体。
//!
//! When the block above is not a container and is not a full cube blocking the hopper,
//! item entities in the suck box are pulled in.

use std::any::Any;

use mc_bamboo_core::{BlockPos, Direction, mth};
use mc_bamboo_data::{BlockAncestor, tags::block_tags};
use mc_bamboo_nbt::Tag;
use mc_bamboo_protocol::item::ItemStack;

use crate::{
    block_entity::{BlockEntity, Watch, block_entity_clock},
    block_hooks::{BlockChange, ItemMove, SEARCH},
    cache::hopper::RejectedPull,
    container::{
        CONTAINER_STACK_LIMIT, Container, Slots, item_max, remove_item, same_item_same_components,
    },
    entity::{Entity, EntityKind, KindPublic},
    shape::Aabb,
    state::{BlockState, ENABLED, FACING_HOPPER},
    world::{DeferredRead, World},
};

/// `HopperBlockEntity.MOVE_ITEM_SPEED`。
pub const MOVE_ITEM_SPEED: i32 = 8;
/// `HopperBlockEntity.HOPPER_CONTAINER_SIZE`。
pub const HOPPER_CONTAINER_SIZE: usize = 5;
/// `HopperBlockEntity.NO_COOLDOWN_TIME`。
pub const NO_COOLDOWN_TIME: i32 = -1;

/// `HopperBlockEntity`。槽位内容在 [`Container`] 里，抽取缓存不入档。
/// Slots live in the container. The pull cache is transient.
pub struct HopperEntity {
    pos: BlockPos,
    /// `cooldownTime`。刚放下时是 -1。
    cooldown_time: i32,
    /// `tickedGameTime` 的相对表示：`now - 上一次真跑的 gameTime`。
    ///
    /// 官方每刻无条件把它写成 `level.getGameTime()`，但只在同一刻里拿两个漏斗
    /// 比大小（决定目标漏斗少不等那一刻），所以绝对基准可以整体平移。
    /// `None` = 官方读盘 / 刚放下的初值 0（绝对时刻），也就是「很久以前」。
    last_tick_age: Option<i64>,
    /// `last_tick_age` 是在哪个 `gameTime` 量出来的；读路径按当前刻补上差值。
    last_tick_now: i64,
    /// 冷却期睡眠。官方这几天里只把 `cooldownTime` 减 1、把时间字段写成世界时间，
    /// 两者都按下面的公式现算，不落到字段里。
    sleep: Option<HopperSleep>,
    /// 这一刻的 `tryMoveItems` 返回 false、并且没有别的可见改动，可以睡到外部叫醒。
    idle: bool,
    /// 已经在闲置睡眠里。读路径按「每刻都跑过」现算 `tickedGameTime`。
    idle_sleeping: bool,
    /// 上次真跑时登记的关注范围，供 `watch()` 交给方块实体表。
    watch: Option<Watch>,
    rejected_pull: Option<Box<RejectedPull>>,
}

/// 冷却期里 `cooldownTime` 每刻 -1、`tickedGameTime` 每刻跟世界时间走。
#[derive(Clone, Copy)]
struct HopperSleep {
    /// 真跑完一次 `pushItemsTick` 的那刻。
    since: i64,
    /// 冷却归零、必须真跑的那一格。
    wake_at: i64,
    /// `since` 那刻的冷却值。
    cooldown: i32,
}

impl HopperEntity {
    /// `newBlockEntity`：刚放下的漏斗。
    pub fn new(pos: BlockPos) -> Self {
        Self {
            pos,
            cooldown_time: NO_COOLDOWN_TIME,
            last_tick_age: None,
            last_tick_now: 0,
            sleep: None,
            idle: false,
            idle_sleeping: false,
            watch: None,
            rejected_pull: None,
        }
    }

    /// `isOnCooldown`：还在冷却里。睡着的按公式现算。
    pub fn is_on_cooldown(&self) -> bool {
        self.cooldown_time() > 0
    }

    /// `isOnCustomCooldown`：冷却比正常的一轮长。只在往空漏斗里放东西时用到。
    pub fn is_on_custom_cooldown(&self) -> bool {
        self.cooldown_time() > MOVE_ITEM_SPEED
    }

    /// `setCooldown`。外部调用前 `wake` 已经把数值算到当前刻。
    pub fn set_cooldown(&mut self, cooldown_time: i32) {
        self.cooldown_time = cooldown_time;
        self.sleep = None;
        self.idle = false;
        self.idle_sleeping = false;
    }

    /// 现在的冷却时间，测试和存档用；睡着的按公式现算。
    pub fn cooldown_time(&self) -> i32 {
        self.cooldown_at(block_entity_clock())
    }

    /// `tickedGameTime`：按当前刻还原绝对时刻，和官方每刻写的值一致。
    pub fn ticked_game_time(&self) -> i64 {
        self.ticked_game_time_at(block_entity_clock())
    }

    /// 读路径用当前刻现算 `now - age`；`None` 是官方读盘后的初值 0。
    fn ticked_game_time_at(&self, now: i64) -> i64 {
        match self.age_at(now) {
            Some(age) => now.saturating_sub(age),
            None => 0,
        }
    }

    /// 相对量，供录制层 / 缓存键用；`None` 对应官方读盘后的初值 0。
    pub fn ticked_game_time_age(&self) -> Option<i64> {
        self.age_at(block_entity_clock())
    }

    /// 安静刻里官方每刻都真跑过，所以时间字段一直是「新鲜」的（age 0）。
    /// 冻结 / 装盒时睡眠已经结束，差值按经过的刻数增长，和官方一样停在原值。
    fn age_at(&self, now: i64) -> Option<i64> {
        if self.sleep.is_some() || self.idle_sleeping {
            return Some(0);
        }
        self.last_tick_age
            .map(|age| age.saturating_add(now.saturating_sub(self.last_tick_now)))
    }

    /// 安静刻的冷却：`since` 之后每刻 -1，到点那刻归零。
    fn cooldown_at(&self, now: i64) -> i32 {
        match self.sleep {
            Some(sleep) => {
                let steps = now
                    .saturating_sub(sleep.since)
                    .min(sleep.wake_at.saturating_sub(sleep.since))
                    .max(0);
                sleep
                    .cooldown
                    .saturating_sub(i32::try_from(steps).unwrap_or(i32::MAX))
            }
            None => self.cooldown_time,
        }
    }

    /// 真跑一次 `pushItemsTick` 之前，把睡眠按官方口径推进到上一刻结束。
    fn begin_tick(&mut self, now: i64) {
        self.materialize_at(now.saturating_sub(1));
    }

    /// 真跑完一次 `pushItemsTick`：相对时间归零。
    fn note_tick(&mut self, now: i64) {
        self.last_tick_age = Some(0);
        self.last_tick_now = now;
        self.sleep = None;
        self.idle_sleeping = false;
    }

    /// 结束睡眠 / 冻结恢复：把冷却和相对时间按公式算到 `tick` 那刻结束。
    /// `tick` 用 `now - 1` 时，当前刻的减量留给真跑的 `pushItemsTick`。
    fn materialize_at(&mut self, tick: i64) {
        let now = block_entity_clock();
        // 闲置睡眠的安静刻官方仍每刻写时间字段，装盒 / 冻结 / 叫醒都要按
        // 「刚跑过」的口径还原；冷却期睡眠则按公式推进。
        if self.idle_sleeping {
            self.sleep = None;
            // 官方在安静刻每刻都跑过：到 `tick` 为止最后一次是 `tick`。
            self.last_tick_age = Some(now.saturating_sub(tick).max(0));
            self.last_tick_now = now;
            self.cooldown_time = 0;
            return;
        }
        if let Some(sleep) = self.sleep.take() {
            let steps = tick
                .saturating_sub(sleep.since)
                .min(sleep.wake_at.saturating_sub(sleep.since))
                .max(0);
            self.cooldown_time = sleep
                .cooldown
                .saturating_sub(i32::try_from(steps).unwrap_or(i32::MAX));
            // 官方在安静刻里每刻都跑过：到 `tick` 为止最后一次是 `tick`。
            self.last_tick_age = Some(now.saturating_sub(tick).max(0));
        } else {
            self.last_tick_age = self.age_at(now);
        }
        self.last_tick_now = now;
    }

    /// 真跑完一次 `tryMoveItems`：记下能不能睡到外部叫醒，以及要关注哪些格子 / 盒子。
    fn note_idle(&mut self, idle: bool, pos: BlockPos, facing: Direction) {
        self.idle = idle;
        if !idle {
            self.watch = None;
            return;
        }
        let above = pos.above();
        let destination = pos.relative(facing);
        // 官方读取的全部输入：自己的状态 / 物品、朝向那一格的方块和容器、
        // 上方一格的方块和容器，以及吸取盒里的物品实体。
        self.watch = Some(Watch {
            cells: vec![pos, above, destination],
            boxes: vec![suck_box(pos)],
        });
    }

    /// 存档读入冷却；`tickedGameTime` 官方不存，读回是构造时的 0。
    pub fn set_cooldown_from_archive(&mut self, cooldown: i32) {
        self.cooldown_time = cooldown;
        self.last_tick_age = None;
        self.last_tick_now = 0;
        self.sleep = None;
        self.idle = false;
        self.idle_sleeping = false;
        self.watch = None;
    }
}

impl BlockEntity for HopperEntity {
    fn pos(&self) -> BlockPos {
        self.pos
    }

    fn tick(&mut self, world: &mut World) {
        push_items_tick(world, self.pos, self);
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }

    fn sleep_from(&mut self, now: i64) -> Option<i64> {
        // 闲置漏斗：没有物品可搬、上方没有容器能给出物品、吸取盒里没有物品实体。
        // 官方这一刻也只是减冷却、写时间字段，接下来每刻都一样，直到某个
        // 关注格或吸取盒发生变化。装盒时按「醒着」处理（见下面的 i64::MAX）。
        if self.idle {
            self.idle = false;
            self.idle_sleeping = true;
            return Some(i64::MAX);
        }
        self.watch = None;
        // 冷却期里每刻只减 1、写世界时间，没有别的可见效果。到冷却归零
        // 那一刻必须真跑；物品实体 / 邻居变化 / `ENABLED` 由外部写统一叫醒。
        let cooldown = self.cooldown_time;
        if cooldown <= 0 {
            self.sleep = None;
            return None;
        }
        let wake_at = now.saturating_add(i64::from(cooldown));
        self.sleep = Some(HopperSleep {
            since: now,
            wake_at,
            cooldown,
        });
        Some(wake_at)
    }

    fn materialize(&mut self, tick: i64) {
        self.materialize_at(tick);
        self.idle = false;
        self.idle_sleeping = false;
        self.watch = None;
    }

    fn watch(&self) -> Option<Watch> {
        self.watch.clone()
    }

    fn skips_border_pause(&self) -> bool {
        self.idle_sleeping
    }

    fn rebase(&mut self, delta: i64) {
        // `last_tick_age` 是相对量，只有量出它的那一刻是绝对的；`None`（官方读盘后的
        // 初值 0）是绝对的 0，官方也不随时间变，不平移。
        // `last_tick_age` is relative; only the instant it was measured at is
        // absolute. `None` (vanilla's post-load 0) is an absolute 0 and is not shifted.
        self.last_tick_now = self.last_tick_now.saturating_add(delta);
        if let Some(sleep) = &mut self.sleep {
            sleep.since = crate::sleep_clock::rebase_instant(sleep.since, delta);
            sleep.wake_at = crate::sleep_clock::rebase_instant(sleep.wake_at, delta);
        }
    }

    fn resleep(&mut self, since: i64, wake_at: i64) {
        // 闲置睡眠跨表没有意义：放回后真跑一次，再按当前状态重新睡。
        if wake_at == i64::MAX || wake_at.saturating_sub(since) == i64::MAX {
            self.cooldown_time = 0;
            self.last_tick_age = Some(0);
            self.last_tick_now = since;
            self.sleep = None;
            self.idle = false;
            self.idle_sleeping = false;
            self.watch = None;
            return;
        }
        // 装盒时冷却已按公式算到源表的最后一刻。放回的 ticker 是醒着的，
        // 这一刻会真跑一次 `pushItemsTick`（自己减这一刻的 1），跑完再由
        // `sleep_from` 重新排日程。这里若重新登记睡眠，读路径会把这一刻的
        // 减量提前算掉，实体阶段的 `entityInside` 就会比官方少看到一刻冷却。
        let cooldown = i32::try_from(wake_at.saturating_sub(since).max(1)).unwrap_or(i32::MAX);
        self.cooldown_time = cooldown;
        self.last_tick_age = Some(0);
        self.last_tick_now = since;
        self.sleep = None;
        self.idle = false;
        self.idle_sleeping = false;
        self.watch = None;
    }

    fn write_additional(&self) -> Result<Vec<(String, Tag)>, crate::archive::Error> {
        // 官方 HopperBlockEntity.saveAdditional 在公共容器键之外只写冷却；
        // tickedGameTime 是绝对时刻，官方不存。
        Ok(vec![(
            "TransferCooldown".to_owned(),
            Tag::Int(self.cooldown_time()),
        )])
    }
}

/// 在 `pos` 的容器上运行一段只读代码。这一格不是容器时是 `None`。
///
/// [`Level::with_container`](crate::Level::with_container) 不返回泛型结果，是为了让
/// `Level` 能当 trait object 用；要结果就借这个函数带出来。
pub(crate) fn query<R>(
    world: &mut World,
    pos: BlockPos,
    f: &mut dyn FnMut(&dyn Container) -> R,
) -> Option<R> {
    world.peek_container(pos, |container| f(container))
}

/// `HopperBlockEntity.pushItemsTick`。滴答器每刻调用它。
pub fn push_items_tick(world: &mut World, pos: BlockPos, entity: &mut HopperEntity) {
    let now = block_entity_clock();
    entity.begin_tick(now);
    entity.cooldown_time = entity.cooldown_time.wrapping_sub(1);
    // 官方每刻写 `tickedGameTime = level.getGameTime()`，会读一次世界时间。
    // 这里只记相对量：读路径按当前刻还原，录制层不再看到这次时间读。
    entity.note_tick(now);
    if !entity.is_on_cooldown() {
        entity.set_cooldown(0);
        let writes = world.content_writes();
        let changed = try_move_items(world, pos, entity);
        let state = world.block_state(pos);
        let facing = state.get(FACING_HOPPER);
        // 只有「没事可做、也没有部分吸入 / 送出」的漏斗才睡到外部叫醒。
        // 冷却期、失败的搬运、被红石锁住都按官方的逐刻推进留在醒着的集合。
        // 世界方块事件拒绝搬运时设了冷却，要按冷却醒来再问，不能睡到外部叫醒；
        // 官方没搬成时冷却总是零，这一条不改官方路径。
        //
        // A vetoed move sets a cooldown and must wake to ask again; vanilla's cooldown is
        // always zero after a failed move, so this leaves the vanilla path unchanged.
        let idle = !changed
            && !entity.is_on_cooldown()
            && world.content_writes() == writes
            && !world.hopper_has_items(pos);
        entity.note_idle(idle, pos, facing);
    }
}

/// `tryMoveItems`：先往外送，送不出去再看能不能往里吸。
fn try_move_items(world: &mut World, pos: BlockPos, entity: &mut HopperEntity) -> bool {
    if entity.is_on_cooldown() {
        return false;
    }
    let state = world.block_state(pos);
    if !state.get(ENABLED) {
        return false;
    }

    let mut changed = false;
    let mut own = own_slots(world, pos);
    if !own.iter().all(ItemStack::is_empty) {
        changed = eject_items(world, pos, entity, &mut own);
    }
    if !inventory_full(&own) {
        changed |= suck_in_items(world, pos, entity, &own);
    }
    if changed {
        entity.set_cooldown(MOVE_ITEM_SPEED);
        set_changed(world, pos);
    }
    changed
}

/// 漏斗自己的五格。
type OwnSlots = [ItemStack; HOPPER_CONTAINER_SIZE];

/// 抄一份漏斗自己的物品栏。搬运期间只有这个漏斗自己动它，每动一格都同步改这一份，
/// 所以一次搬运只抄一次。这一格不是容器时当成空的。
///
/// Copies the hopper's own slots. Only the hopper itself touches them during a transfer and
/// every such edit is mirrored here, so one copy lasts a whole transfer. No container counts
/// as empty.
fn own_slots(world: &mut World, pos: BlockPos) -> OwnSlots {
    query(world, pos, &mut |container| {
        std::array::from_fn(|slot| {
            if slot < container.size() {
                container.get(slot)
            } else {
                ItemStack::empty()
            }
        })
    })
    .unwrap_or_default()
}

/// `inventoryFull`：每一格都有东西，而且数量都到物品自己的堆叠上限。
fn inventory_full(own: &OwnSlots) -> bool {
    own.iter()
        .all(|stack| !stack.is_empty() && stack.count == item_max(stack))
}

#[derive(Clone, Copy)]
pub(crate) enum Search {
    Pull(Option<i32>),
    Push,
    Dropper,
}

#[derive(Clone, Copy)]
pub(crate) enum Found {
    Block,
    Entity(Option<i32>),
}

#[cold]
#[inline(never)]
pub(crate) fn deny_search(
    world: &World,
    origin: BlockPos,
    target: BlockPos,
    kind: Search,
    found: Found,
) -> bool {
    world.vetoes(BlockChange::Search {
        origin,
        target,
        cart: match kind {
            Search::Pull(cart) => cart,
            _ => None,
        },
        container: match found {
            Found::Entity(uid) => uid,
            _ => None,
        },
        found: !matches!(found, Found::Entity(None)),
        pull: matches!(kind, Search::Pull(_)),
        dropper: matches!(kind, Search::Dropper),
    })
}

/// `ejectItems`：把朝向那一格的容器塞满一个物品。`own` 是 [`own_slots`]，送走的从里面扣掉。
///
/// `ejectItems`. `own` is [`own_slots`]; what leaves is taken out of it too.
fn eject_items(
    world: &mut World,
    pos: BlockPos,
    entity: &mut HopperEntity,
    own: &mut OwnSlots,
) -> bool {
    let facing = world.block_state(pos).get(FACING_HOPPER);
    let destination = pos.relative(facing);
    let direction = facing.opposite();

    let destination_entity = match query(world, destination, &mut |container| {
        is_full_container(container, Some(direction))
    }) {
        Some(full) => {
            if world.watches(SEARCH)
                && deny_search(world, pos, destination, Search::Push, Found::Block)
            {
                entity.set_cooldown(MOVE_ITEM_SPEED);
                return false;
            }
            if full {
                return false;
            }
            None
        }
        None => {
            // `getContainerAt` 先选方块容器，只有缺失时才抽一次实体容器。
            // `getContainerAt` chooses the block container first and only draws an entity if absent.
            let selected = pick_entity_container(world, block_cell(destination), None);
            if world.watches(SEARCH)
                && deny_search(
                    world,
                    pos,
                    destination,
                    Search::Push,
                    Found::Entity(selected),
                )
            {
                entity.set_cooldown(MOVE_ITEM_SPEED);
                return false;
            }
            let Some(uid) = selected else {
                return false;
            };
            world.unpack_entity_container_loot_table(uid);
            let full = world.entity(uid).is_none_or(|mut entity| {
                entity_container_slots(&mut entity)
                    .is_none_or(|slots| is_full_container(&slots, Some(direction)))
            });
            if full {
                return false;
            }
            Some(uid)
        }
    };

    for (slot, kept) in own.iter_mut().enumerate() {
        if kept.is_empty() {
            continue;
        }
        let item = kept.clone();
        // 世界方块事件（Paper 的 `InventoryMoveItemEvent`）：拒绝时这次不送，冷却 8 刻再试。
        // A vetoed push gives up this tick and cools down for eight ticks, as Paper does.
        if world.vetoes_move(|| ItemMove {
            from: pos,
            to: destination,
            from_entity: None,
            to_entity: destination_entity,
            item: item.item,
            count: 1,
            source_initiated: true,
        }) {
            entity.set_cooldown(MOVE_ITEM_SPEED);
            return false;
        }
        // 官方先 `removeItem(1)` 再 `addItem`，失败时靠同一个对象把整堆放回去。
        // 这里两侧都是静默写：内容真变了才叫醒关注这两格的睡眠漏斗。
        let mut taken = ItemStack::empty();
        let mut inserted = None;
        let source = world.silent_container(pos, &mut |container| {
            taken = remove_item(container, slot, 1);
        });
        if source.is_none() {
            continue;
        }
        if let Some(uid) = destination_entity {
            let mut taken = Some(taken);
            world.with_listed_entity_mut(uid, &mut |entity| {
                if let Some(mut slots) = entity_container_slots(entity)
                    && let Some(stack) = taken.take()
                {
                    inserted = Some(add_item(&mut slots, stack, Some(direction)));
                }
            });
        } else {
            world.silent_container(destination, &mut |container| {
                inserted = Some(add_item(container, taken.clone(), Some(direction)));
            });
        }
        let Some(inserted) = inserted else {
            world.silent_container(pos, &mut |container| container.set(slot, item.clone()));
            continue;
        };

        if inserted.remaining.is_empty() {
            // `addItem` 成功时两侧的静默写已经各自通知过。冷却和比较器通知照官方。
            if destination_entity.is_none() {
                let destination_state = world.block_state(destination);
                if inserted.was_empty && destination_state.is_a(BlockAncestor::HopperBlock) {
                    apply_hopper_cooldown(world, destination, Some(entity.ticked_game_time()));
                }
                set_changed(world, destination);
            }
            // `removeItem(1)` 取走的那一个。
            // The one `removeItem(1)` took.
            kept.count -= 1;
            if kept.count <= 0 {
                *kept = ItemStack::empty();
            }
            return true;
        }

        // 放不进去，槽位恢复成原来的整堆。
        world.silent_container(pos, &mut |container| container.set(slot, item.clone()));
    }
    false
}

/// 往空漏斗里放东西时，官方让目标漏斗少等一刻。
///
/// `from_ticked_game_time` 是来源的位置上也有漏斗时的 `tickedGameTime`。来源不是漏斗
/// （比如投掷器）时是 `None`，目标漏斗不会少等。
pub(crate) fn apply_hopper_cooldown(
    world: &mut World,
    pos: BlockPos,
    from_ticked_game_time: Option<i64>,
) {
    world.with_hopper(pos, &mut |destination| {
        if destination.is_on_custom_cooldown() {
            return;
        }
        let skip = i32::from(
            from_ticked_game_time.is_some_and(|from| destination.ticked_game_time() >= from),
        );
        destination.set_cooldown(MOVE_ITEM_SPEED - skip);
    });
}

/// 物品实体的盒子和漏斗方块重叠时，`HopperBlock.entityInside` 会试着吸它。
///
/// 吸取盒比方块高。只落在漏斗上方、没有碰到这一格的物品，要等漏斗自己的 tick
/// 走 `suckInItems`，不在这里吸。
///
/// When the item overlaps the hopper block, `HopperBlock.entityInside` tries to pull it in.
///
/// The suck box is taller than the block. An item that only sits above the hopper, without
/// touching this cell, waits for the hopper tick's `suckInItems`.
/// `ItemEntity.tick` 发 `SuckIntoHopper` 之前扫的格子。精确和并行两种驱动、
/// 闲置漏斗能不能睡，都必须用这一份判定：差一格就会漏一次 `entityInside`。
///
/// The cells an item can trigger `entityInside` on. Both entity drivers and the
/// idle-hopper sleep gate use this exact range.
pub fn hopper_cells_touched(bounds: Aabb) -> (BlockPos, BlockPos) {
    (
        BlockPos::new(
            mth::floor(bounds.min_x),
            mth::floor(bounds.min_y) - 2,
            mth::floor(bounds.min_z),
        ),
        BlockPos::new(
            mth::floor(bounds.max_x),
            mth::floor(bounds.max_y),
            mth::floor(bounds.max_z),
        ),
    )
}

/// 这一件物品会不会对 `pos` 这一格触发 `HopperBlock.entityInside`。
/// 判定和 [`intersects_block`] / [`intersects_suck_box`] 共用同一组形状。
///
/// Whether this item triggers `entityInside` for the hopper at `pos`.
pub fn item_touches_hopper(item: &Entity, pos: BlockPos) -> bool {
    intersects_block(item, pos) && intersects_suck_box(item, pos)
}

/// `ItemEntity.tick` 发 `SuckIntoHopper` 之前用 `any_hopper_in` 扫的那片格子里，
/// 真正有漏斗方块的位置。精确 / 并行两种驱动和闲置漏斗睡眠门控共用它。
///
/// The hopper cells in the range that `ItemEntity.tick` scans before emitting
/// `SuckIntoHopper`. Shared by both entity drivers and the idle sleep gate.
pub fn entity_inside_cells(world: &World, bounds: Aabb) -> Vec<BlockPos> {
    let (min, max) = hopper_cells_touched(bounds);
    let mut found = Vec::new();
    for y in min.y..=max.y {
        for z in min.z..=max.z {
            for x in min.x..=max.x {
                let pos = BlockPos::new(x, y, z);
                if world
                    .block_state(pos)
                    .is_a(mc_bamboo_data::BlockAncestor::HopperBlock)
                {
                    found.push(pos);
                }
            }
        }
    }
    found
}

pub(crate) fn suck_touching_item(world: &mut World, item: &mut Entity) {
    if item.removed || entity_inside_cells(world, item.bounding_box()).is_empty() {
        return;
    }
    let Some(ground) = item.ground() else {
        return;
    };
    if ground.stack.is_empty() {
        return;
    }
    let hoppers = entity_inside_cells(world, item.bounding_box());
    for pos in hoppers {
        if item.removed {
            break;
        }
        // 官方先要求实体碰到这一格（`Shapes.block()`），再要求吸取盒。
        // Vanilla requires the entity to touch this cell (`Shapes.block()`), then the suck box.
        if !item_touches_hopper(item, pos) {
            continue;
        }
        world.with_block_entity_for_entity::<HopperEntity, _>(pos, |hopper, world| {
            try_move_touching(world, pos, hopper, item);
        });
    }
}

/// `suckInItems`：从上面一格的容器里拿一个物品。
///
/// 上方没有容器时改去吸落在漏斗里和上方的物品实体，见 [`suck_touching_item`]。
///
/// When the block above is not a container, items sitting in and above the hopper are pulled in
/// instead. See [`suck_touching_item`].
///
/// `own` 是 [`own_slots`]：`canTakeItem(into, slot, stack)` 看的是目标漏斗此刻的整张槽位表，
/// 不是即将取出的那一个。成功拿走一件就返回，失败又原样放回，所以这一份一直够用。
///
/// `own` is [`own_slots`]: `canTakeItem(into, slot, stack)` looks at the destination hopper's
/// whole slot list, not the single item about to be removed. The first success returns and a
/// failure restores everything, so the copy stays valid.
fn suck_in_items(
    world: &mut World,
    pos: BlockPos,
    entity: &mut HopperEntity,
    own: &OwnSlots,
) -> bool {
    let above = pos.above();
    // 只读探测：上方没有方块容器时先找实体容器（运输船），最后才吸物品实体。
    // 官方 `getSourceContainer` 只读，不该把上面那个漏斗叫醒。
    let Some(mut offered) = next_offer(world, above, 0, own) else {
        return suck_from_entity_container(world, pos, entity)
            .unwrap_or_else(|| suck_ground_items(world, pos, entity));
    };
    if world.watches(SEARCH) && deny_search(world, pos, above, Search::Pull(None), Found::Block) {
        entity.set_cooldown(MOVE_ITEM_SPEED);
        return false;
    }
    // 上面的容器也是漏斗时，`from instanceof HopperBlockEntity` 成立。
    let mut from_ticked_game_time = None;
    let above_is_hopper = world.block_state(above).is_a(BlockAncestor::HopperBlock);
    if above_is_hopper {
        world.peek_hopper(above, &mut |hopper| {
            from_ticked_game_time = Some(hopper.ticked_game_time());
        });
    }
    while let Some(Offer { index, slot, item }) = offered {
        // 世界方块事件：拒绝时这次不吸，冷却 8 刻再试。
        // A vetoed pull gives up this tick and cools down for eight ticks.
        if world.vetoes_move(|| ItemMove {
            from: above,
            to: pos,
            from_entity: None,
            to_entity: None,
            item: item.item,
            count: 1,
            source_initiated: false,
        }) {
            entity.set_cooldown(MOVE_ITEM_SPEED);
            return false;
        }

        let source_state = world.block_state(above);
        let mut taken = ItemStack::empty();
        let taken_ok = world.silent_container(above, &mut |container| {
            taken = remove_item(container, slot, 1);
        });
        if taken_ok.is_none() {
            offered = next_offer(world, above, index + 1, own).flatten();
            continue;
        }
        let mut inserted = None;
        let into_written = world.silent_container(pos, &mut |container| {
            inserted = Some(add_item(container, taken.clone(), None));
        });
        let Some(inserted) = inserted.filter(|_| into_written.is_some()) else {
            world.silent_container(above, &mut |container| container.set(slot, item.clone()));
            offered = next_offer(world, above, index + 1, own).flatten();
            continue;
        };

        if inserted.remaining.is_empty() {
            if inserted.was_empty {
                let skip =
                    from_ticked_game_time.is_some_and(|from| entity.ticked_game_time() >= from);
                entity.set_cooldown(MOVE_ITEM_SPEED - i32::from(skip));
            }
            // 官方的顺序：来源的 `removeItem`（箱子这类会 `setChanged`，漏斗不会）、
            // 自己的 `tryMoveInItem`、来源的 `setChanged`，最后 `tryMoveItems` 再通知自己。
            // 重复的通知排不出新刻，所以只有上面是漏斗时要先通知自己。
            //
            // Vanilla order: the source's `removeItem` (a chest calls `setChanged`, a hopper
            // does not), this hopper's `tryMoveInItem`, the source's `setChanged`, and finally
            // `tryMoveItems` tells this hopper again. Repeated notifications queue no new tick,
            // so only a hopper above needs this hopper told first.
            //
            // 这个漏斗的实体正拿在外面，通知自己的那一条会排进延后读取的队列；上面那条
            // 也得排进同一个队列，才能跟在后面。
            // This hopper's entity is out, so telling itself goes into the deferred-read queue;
            // the one for the hopper above has to queue there too to stay behind it.
            if above_is_hopper {
                set_changed(world, pos);
                let block = world.block_state(above).block();
                world.defer_block_entity_read(DeferredRead::OutputSignal { pos: above, block });
            } else {
                set_changed(world, above);
                crate::composter::source_changed_again(world, above, source_state);
            }
            return true;
        }

        // 放回去是对同一个官方容器 `setItem`，输出容器的 `setChanged` 又会清空一次。
        // Putting it back is `setItem` on the same vanilla container, whose output `setChanged` empties again.
        world.silent_container(above, &mut |container| container.set(slot, item.clone()));
        crate::composter::source_changed_again(world, above, source_state);
        offered = next_offer(world, above, index + 1, own).flatten();
    }
    false
}

/// 上面的容器愿意给的一堆，见 [`next_offer`]。
struct Offer {
    /// 在 `getSlotsForFace(DOWN)` 里排第几。
    index: usize,
    slot: usize,
    item: ItemStack,
}

/// `suckInItems` 从上面那个容器里挑东西：从它朝下的第 `from` 个槽起，第一个有东西、又肯放进
/// `into` 的（`canTakeItemFromContainer`）。外层 `None` 是那一格没有容器。
///
/// How `suckInItems` picks from the container above: starting at the `from`-th slot of its
/// down face, the first non-empty one that may go into `into` (`canTakeItemFromContainer`).
/// The outer `None` means there is no container.
fn next_offer(
    world: &mut World,
    above: BlockPos,
    from: usize,
    into: &[ItemStack],
) -> Option<Option<Offer>> {
    query(world, above, &mut |container| {
        let listed = container.slots_for_face(Direction::Down);
        let count = listed.map_or_else(|| container.size(), <[usize]>::len);
        (from..count).find_map(|index| {
            let slot = listed.map_or(index, |slots| slots[index]);
            let item = container.get(slot);
            let offered = !item.is_empty()
                && can_take_item_from_container(
                    container,
                    &item,
                    slot,
                    Direction::Down,
                    into,
                    CONTAINER_STACK_LIMIT,
                );
            offered.then_some(Offer { index, slot, item })
        })
    })
}

/// `getContainerAt` 的后半段：`pos` 那一格没有方块容器时，在那一格里随机挑一个容器实体
/// （抽一次 `nextInt(size)`），先解包它的战利品表。没有容器实体时是 `None`。
///
/// The second half of `getContainerAt`: with no block container at `pos`, pick a random
/// container entity in that cell (one `nextInt(size)`) and unpack its loot table first.
/// `None` when the cell has no container entity.
pub(crate) fn entity_container_at(world: &mut World, pos: BlockPos) -> Option<i32> {
    let uid = pick_entity_container(world, block_cell(pos), None)?;
    world.unpack_entity_container_loot_table(uid);
    Some(uid)
}

/// 在容器实体 `uid` 的槽位上运行 `f`。实体不在或不是容器时什么都不做，返回 `false`。
///
/// Run `f` on the slots of container entity `uid`. Returns `false` and does nothing when the
/// entity is gone or is not a container.
pub(crate) fn with_entity_container(
    world: &mut World,
    uid: i32,
    f: &mut dyn FnMut(&mut dyn Container),
) -> bool {
    let mut ran = false;
    world.with_listed_entity_mut(uid, &mut |entity| {
        if let Some(mut slots) = entity_container_slots(entity) {
            f(&mut slots);
            ran = true;
        }
    });
    ran
}

/// 投掷器搜索被取消时返回错误，避免把物品抛出或更新比较器。
/// A cancelled lookup skips both ejection and comparator updates.
pub(crate) fn dropper_target(
    world: &mut World,
    source: BlockPos,
    pos: BlockPos,
) -> Result<Option<i32>, ()> {
    let selected = pick_entity_container(world, block_cell(pos), None);
    if world.watches(SEARCH)
        && deny_search(world, source, pos, Search::Dropper, Found::Entity(selected))
    {
        return Err(());
    }
    Ok(selected)
}

/// 往已选中的实体容器放入一件。 / Insert one item into the chosen entity container.
pub(crate) fn add_item_to_entity_container(
    world: &mut World,
    (source, pos): (BlockPos, BlockPos),
    uid: i32,
    stack: ItemStack,
    direction: Direction,
) -> Added {
    world.unpack_entity_container_loot_table(uid);
    // 世界方块事件拒绝时当成一件都塞不进去。 / A veto counts as nothing fitting.
    if world.vetoes_move(|| ItemMove {
        from: source,
        to: pos,
        from_entity: None,
        to_entity: Some(uid),
        item: stack.item,
        count: stack.count,
        source_initiated: true,
    }) {
        return Added {
            remaining: stack,
            was_empty: false,
        };
    }
    let mut stack = Some(stack);
    let mut added = None;
    with_entity_container(world, uid, &mut |container| {
        if let Some(stack) = stack.take() {
            added = Some(add_item(container, stack, Some(direction)));
        }
    });
    added.unwrap_or_else(|| Added {
        remaining: stack.take().unwrap_or_default(),
        was_empty: false,
    })
}

fn entity_container_slots(entity: &mut Entity) -> Option<Slots<'_>> {
    let items = match &mut entity.kind {
        EntityKind::Boat(boat) => &mut boat.chest.as_mut()?.items,
        EntityKind::Minecart(cart) if cart.is_container() => &mut cart.items,
        _ => return None,
    };
    Some(Slots::new(items))
}

fn block_cell(pos: BlockPos) -> Aabb {
    let x = f64::from(pos.x);
    let y = f64::from(pos.y);
    let z = f64::from(pos.z);
    Aabb::new(x, y, z, x + 1.0, y + 1.0, z + 1.0)
}

/// 官方 `HopperBlockEntity.getEntityContainer`（`EntitySelector.CONTAINER_ENTITY_SELECTOR`）：
/// 收集 `cell` 内全部活着的容器实体（运输船、运输矿车、漏斗矿车），非空时用
/// `level.getRandom().nextInt(size)` 随机挑一个（size 为 1 也要抽一次），
/// 不能取最小 uid，否则世界随机源少抽一次。
///
/// Vanilla `HopperBlockEntity.getEntityContainer` (`EntitySelector.CONTAINER_ENTITY_SELECTOR`):
/// collect every live container entity (chest boat, chest minecart, hopper minecart) overlapping
/// `cell`, and when non-empty draw `level.getRandom().nextInt(size)` (even for size 1).
fn pick_entity_container(world: &mut World, cell: Aabb, exclude: Option<i32>) -> Option<i32> {
    let mut first = None;
    let mut more = Vec::new();
    world.level().for_each_entity_in_section_order(cell, &mut |found| {
        if exclude != Some(found.uid) && !found.removed
            && (matches!(&found.kind, KindPublic::Boat(boat) if crate::entity::boat::is_chest(boat.entity_type))
                || matches!(&found.kind, KindPublic::Minecart(cart)
                    if crate::entity::minecart::MinecartKind::from_entity_type(cart.entity_type)
                        .is_some_and(|kind| kind.container_size() > 0)))
        {
            if first.is_none() {
                first = Some(found.uid);
            } else {
                more.push(found.uid);
            }
        }
    });
    let first = first?;
    let bound = i32::try_from(more.len() + 1).ok()?;
    match world.random().next_int(bound) {
        0 => Some(first),
        n => more.get(n as usize - 1).copied(),
    }
}

/// 借读已解包的运输船或容器矿车。正在 tick 的实体和缺失的行不可见。
/// Borrow an unpacked chest boat or container cart. A missing or ticking row is invisible.
pub(crate) fn vehicle_items<'a>(world: &'a World, uid: i32) -> Option<&'a [ItemStack]> {
    use crate::entity::KindState;
    let table = world.level().entities_table();
    match &table.row_at(table.row_of(uid)?)?.state.kind {
        KindState::Boat(boat) => Some(&boat.chest.as_ref()?.items),
        KindState::Minecart(cart) if cart.is_container() => Some(&cart.items),
        _ => None,
    }
}

/// `HopperBlockEntity.getSourceContainer` 的实体容器分支（官方
/// `getEntityContainer` / `CONTAINER_ENTITY_SELECTOR`）：漏斗上方 1×1×1 内
/// 活着的运输船或容器矿车。`ContainerEntity.getChestVehicleItem` /
/// `removeChestVehicleItem` 在读槽位之前先解包战利品表。没有实体容器时返回
/// `None`，调用方改吸地上的物品实体。
///
/// The entity-container branch of `getSourceContainer` (`getEntityContainer` /
/// `CONTAINER_ENTITY_SELECTOR`): a live chest boat or container minecart in the
/// 1x1x1 cell above the hopper. Its loot table is unpacked before the slots are
/// read. `None` means no entity container, so the caller falls back to ground items.
fn suck_from_entity_container(
    world: &mut World,
    pos: BlockPos,
    entity: &mut HopperEntity,
) -> Option<bool> {
    let selected = pick_entity_container(world, block_cell(pos.above()), None);
    if world.watches(SEARCH)
        && deny_search(
            world,
            pos,
            pos.above(),
            Search::Pull(None),
            Found::Entity(selected),
        )
    {
        entity.set_cooldown(MOVE_ITEM_SPEED);
        return Some(false);
    }
    let Some(uid) = selected else {
        entity.rejected_pull = None;
        return None;
    };
    // `unpackChestVehicleLootTable(null)`：漏斗读的是容器接口，没有玩家 / 幸运值。
    world.unpack_entity_container_loot_table(uid);
    let target = RejectedPull::read_target(world, pos);
    // 有插件监听物品搬运时每次试放都先问监听方，不拿上次失败的记录跳过。
    // With a listener on item moves every attempt asks it first; no failed attempt is skipped.
    if !world.watches(crate::block_hooks::MOVE)
        && entity
            .rejected_pull
            .as_ref()
            .is_some_and(|record| record.replay(world, target, uid))
    {
        return Some(false);
    }
    entity.rejected_pull = None;
    // 两种车船都是普通槽位。canTakeItem 恒真，失败时还原整堆，
    // 所以只复制试放的一件，成功后才扣来源。保持从小到大的试放次序。
    // Both vehicles use ordinary slots. canTakeItem always succeeds and a
    // failed insertion restores the stack. Offer one copy in slot order
    // and debit the source only after success.
    let mut next = 0;
    loop {
        let items = vehicle_items(world, uid)?;
        let Some((slot, item)) = items
            .iter()
            .enumerate()
            .skip(next)
            .find(|(_, s)| !s.is_empty())
        else {
            if next != 0 {
                entity.rejected_pull = RejectedPull::record(world, target, uid);
            }
            return Some(false);
        };
        next = slot + 1;
        let taken = crate::container::copy_with_count(item, 1);
        if world.vetoes_move(|| ItemMove {
            from: pos.above(),
            to: pos,
            from_entity: Some(uid),
            to_entity: None,
            item: taken.item,
            count: 1,
            source_initiated: false,
        }) {
            entity.set_cooldown(MOVE_ITEM_SPEED);
            return Some(false);
        }
        let Some(inserted) = world.silent_container(pos, &mut |container| {
            add_item(container, taken.clone(), None)
        }) else {
            return Some(false);
        };
        if !inserted.remaining.is_empty() {
            continue;
        }
        world.with_listed_entity_mut(uid, &mut |found| {
            if let Some(mut slots) = entity_container_slots(found)
                && slot < slots.size()
            {
                remove_item(&mut slots, slot, 1);
            }
        });
        if inserted.was_empty {
            entity.set_cooldown(MOVE_ITEM_SPEED);
        }
        return Some(true);
    }
}

/// `MinecartHopper.suckInItems`：先走 `HopperBlockEntity.suckInItems(level, this)`
/// （从上方容器方块 / 上方容器实体抽一件，或从 `SUCK_AABB` 平移 `(x-0.5, y, z-0.5)`
/// 吸地上物品，因 `isGridAligned() == false` 不被上方完整方块挡住），失败再从
/// 碰撞盒膨胀 `(0.25, 0, 0.25)` 里吸活着的物品实体。成功一件就置 `consumed_item_this_frame`。
///
/// `MinecartHopper.suckInItems`: first runs `HopperBlockEntity.suckInItems(level, this)`
/// (pull one item from a block or entity container above, or suck ground items in
/// `SUCK_AABB.move(x - 0.5, y, z - 0.5)` with `isGridAligned() == false`), then falls back
/// to ground items in `bb.inflate(0.25, 0, 0.25)`. Sets `consumed_item_this_frame` on success.
pub(crate) fn suck_minecart(world: &mut World, me: &mut Entity) {
    use crate::entity::minecart::MinecartKind;
    let me_uid = me.id;
    let pos = me.position;
    let inflate_area = me.bounding_box().inflate(0.25, 0.0, 0.25);
    let EntityKind::Minecart(cart) = &mut me.kind else {
        return;
    };
    if cart.kind() != MinecartKind::Hopper || !cart.enabled || cart.consumed_item_this_frame {
        return;
    }
    if suck_minecart_from_above(world, me_uid, pos, &mut cart.items)
        || suck_items_in_area_into_cart(
            world,
            inflate_area,
            (me_uid, BlockPos::containing(pos)),
            &mut cart.items,
        )
    {
        cart.consumed_item_this_frame = true;
    }
}

/// `HopperBlockEntity.suckInItems(level, minecartHopper)`：`getLevelY() = y + 0.5`，
/// 所以上方坐标是 `(x, y + 1.5, z)`；`isGridAligned() == false` 故不检查上方完整方块。
///
/// `HopperBlockEntity.suckInItems(level, minecartHopper)`: `getLevelY() = y + 0.5`,
/// so the cell above is `(x, y + 1.5, z)`; `isGridAligned() == false` skips full-block blocking.
fn suck_minecart_from_above(
    world: &mut World,
    me_uid: i32,
    pos: mc_bamboo_core::Vec3,
    cart_items: &mut [ItemStack],
) -> bool {
    let above_y = pos.y + 1.5;
    let above = BlockPos::containing(mc_bamboo_core::Vec3::new(pos.x, above_y, pos.z));
    if let Some(mut offered) = next_offer(world, above, 0, cart_items) {
        if world.watches(SEARCH)
            && deny_search(
                world,
                BlockPos::containing(pos),
                above,
                Search::Pull(Some(me_uid)),
                Found::Block,
            )
        {
            return false;
        }
        while let Some(Offer { index, slot, item }) = offered {
            // 世界方块事件拒绝时这一刻不吸。 / A veto skips this tick's pull.
            if world.vetoes_move(|| ItemMove {
                from: above,
                to: BlockPos::containing(pos),
                from_entity: None,
                to_entity: Some(me_uid),
                item: item.item,
                count: 1,
                source_initiated: false,
            }) {
                return false;
            }
            let source_state = world.block_state(above);
            let mut taken = ItemStack::empty();
            if world
                .silent_container(above, &mut |container| {
                    taken = remove_item(container, slot, 1);
                })
                .is_none()
            {
                offered = next_offer(world, above, index + 1, cart_items).flatten();
                continue;
            }
            let inserted = add_item(&mut Slots::new(cart_items), taken, None);
            if inserted.remaining.is_empty() {
                set_changed(world, above);
                crate::composter::source_changed_again(world, above, source_state);
                return true;
            }
            // 放回去是对同一个官方容器 `setItem`，输出容器的 `setChanged` 又会清空一次。
            // Putting it back is `setItem` on the same vanilla container, whose output `setChanged` empties again.
            world.silent_container(above, &mut |container| container.set(slot, item.clone()));
            crate::composter::source_changed_again(world, above, source_state);
            offered = next_offer(world, above, index + 1, cart_items).flatten();
        }
        return false;
    }

    // 上方没有方块容器时，`getEntityContainer` 在以 `(x, y + 1.5, z)` 为中心的 1x1x1 里找容器实体。
    let entity_cell = Aabb::new(
        pos.x - 0.5,
        above_y - 0.5,
        pos.z - 0.5,
        pos.x + 0.5,
        above_y + 0.5,
        pos.z + 0.5,
    );
    let selected = pick_entity_container(world, entity_cell, Some(me_uid));
    if world.watches(SEARCH)
        && deny_search(
            world,
            BlockPos::containing(pos),
            above,
            Search::Pull(Some(me_uid)),
            Found::Entity(selected),
        )
    {
        return false;
    }
    if let Some(container_entity) = selected {
        world.unpack_entity_container_loot_table(container_entity);
        let mut items = match world.entity(container_entity).map(|found| found.kind) {
            Some(EntityKind::Boat(data)) => match data.chest {
                Some(chest) => chest.items,
                None => return false,
            },
            Some(EntityKind::Minecart(cart)) if cart.is_container() => cart.items,
            _ => return false,
        };
        let into_slots = cart_items.to_vec();
        for slot in 0..items.len() {
            let item = items[slot].clone();
            if item.is_empty() {
                continue;
            }
            if !can_take_item_from_container(
                &Slots::new(&mut items),
                &item,
                slot,
                Direction::Down,
                &into_slots,
                CONTAINER_STACK_LIMIT,
            ) {
                continue;
            }
            if world.vetoes_move(|| ItemMove {
                from: above,
                to: BlockPos::containing(pos),
                from_entity: Some(container_entity),
                to_entity: Some(me_uid),
                item: item.item,
                count: 1,
                source_initiated: false,
            }) {
                return false;
            }
            let taken = remove_item(&mut Slots::new(&mut items), slot, 1);
            let inserted = add_item(&mut Slots::new(cart_items), taken, None);
            if inserted.remaining.is_empty() {
                world.with_listed_entity_mut(
                    container_entity,
                    &mut |found| match &mut found.kind {
                        EntityKind::Boat(data) => {
                            if let Some(chest) = &mut data.chest {
                                chest.items.clone_from_slice(&items);
                            }
                        }
                        EntityKind::Minecart(cart)
                            if cart.is_container() && cart.items.len() == items.len() =>
                        {
                            cart.items.clone_from_slice(&items);
                        }
                        _ => {}
                    },
                );
                return true;
            }
            items[slot] = item;
        }
        return false;
    }

    // `getItemsAtAndAbove`：`Hopper.SUCK_AABB.move(x - 0.5, (y + 0.5) - 0.5, z - 0.5)`。
    let above_area = Aabb::new(
        pos.x - 0.5,
        pos.y + 11.0 / 16.0,
        pos.z - 0.5,
        pos.x + 0.5,
        pos.y + 2.0,
        pos.z + 0.5,
    );
    suck_items_in_area_into_cart(
        world,
        above_area,
        (me_uid, BlockPos::containing(pos)),
        cart_items,
    )
}

/// 在 `area` 里按 `HopperBlockEntity.addItem(Container, ItemEntity)` 依次吸活着的物品实体。
/// 只有整堆全部放进容器才返回 `true`；部分放进只改地上物品数量并继续下一件。
///
/// Offer live item entities in `area` to `HopperBlockEntity.addItem(Container, ItemEntity)`.
/// Returns `true` only when the whole stack fits; a partial fit updates the entity and continues.
fn suck_items_in_area_into_cart(
    world: &mut World,
    area: Aabb,
    (cart, cell): (i32, BlockPos),
    cart_items: &mut [ItemStack],
) -> bool {
    let mut ids = Vec::new();
    world.level().for_each_entity_in(area, &mut |public| {
        if !public.removed && matches!(public.kind, KindPublic::Item { .. }) {
            ids.push(public.uid);
        }
    });
    ids.sort_unstable();
    for id in ids {
        let Some(stack) = world.entity(id).and_then(|entity| {
            if entity.removed || !entity.bounding_box().intersects(area) {
                return None;
            }
            entity
                .ground()
                .and_then(|ground| (!ground.stack.is_empty()).then(|| ground.stack.clone()))
        }) else {
            continue;
        };
        if world.vetoes_pickup(cell, Some(cart), id, &stack) {
            continue;
        }
        let added = add_item(&mut Slots::new(cart_items), stack, None);
        if added.remaining.is_empty() {
            world.with_listed_entity_mut(id, &mut |entity| {
                if let Some(ground) = entity.ground_mut() {
                    ground.stack = ItemStack::empty();
                }
                entity.discard();
            });
            return true;
        }
        world.with_listed_entity_mut(id, &mut |entity| {
            if let Some(ground) = entity.ground_mut() {
                ground.stack = added.remaining.clone();
            }
        });
    }
    false
}

/// `Hopper.SUCK_AABB`：方块内 x/z 整格，y 从 11/16 到 2。
///
/// `Hopper.SUCK_AABB`: a full block on x/z, y from 11/16 to 2.
pub fn suck_box(pos: BlockPos) -> Aabb {
    Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y) + 11.0 / 16.0,
        f64::from(pos.z),
        f64::from(pos.x + 1),
        f64::from(pos.y) + 2.0,
        f64::from(pos.z + 1),
    )
}

fn intersects_suck_box(item: &Entity, pos: BlockPos) -> bool {
    item.bounding_box().intersects(suck_box(pos))
}

/// 漏斗这一格的完整方块。`getEntityInsideCollisionShape` 默认是 `Shapes.block()`。
///
/// The hopper cell as a full cube. `getEntityInsideCollisionShape` defaults to `Shapes.block()`.
fn intersects_block(item: &Entity, pos: BlockPos) -> bool {
    item.bounding_box().intersects(Aabb::new(
        f64::from(pos.x),
        f64::from(pos.y),
        f64::from(pos.z),
        f64::from(pos.x + 1),
        f64::from(pos.y + 1),
        f64::from(pos.z + 1),
    ))
}

/// 上面没有容器时，`getItemsAtAndAbove` 里还活着的物品逐个 `addItem`。
///
/// With no container above, each living item from `getItemsAtAndAbove` is offered to `addItem`.
fn suck_ground_items(world: &mut World, pos: BlockPos, hopper: &mut HopperEntity) -> bool {
    let above = pos.above();
    let above_state = world.block_state(above);
    // 漏斗方块实体总是对齐格子。完整碰撞并且不在 `DOES_NOT_BLOCK_HOPPERS` 里就吸不到。
    // A block hopper is grid-aligned. A full collision outside `DOES_NOT_BLOCK_HOPPERS` blocks the suck.
    if above_state.is_collision_shape_full_block()
        && !above_state.is_tagged(block_tags::DOES_NOT_BLOCK_HOPPERS)
    {
        return false;
    }
    let area = suck_box(pos);
    // 空间索引按 uid 升序给出和吸取盒相交的实体，和官方 `getEntitiesOfClass` 的候选
    // 相同；前一件吸入时可能改了后面的实体，所以只先记 ID，逐个重新读当前状态。
    let mut ids = Vec::new();
    world
        .level()
        .for_each_entity_in(area, &mut |public| ids.push(public.uid));
    for id in ids {
        let stack = world.entity(id).and_then(|entity| {
            if entity.removed || !entity.bounding_box().intersects(area) {
                return None;
            }
            entity.ground().and_then(|item| {
                if item.stack.is_empty() {
                    None
                } else {
                    Some(item.stack.clone())
                }
            })
        });
        let Some(stack) = stack else {
            continue;
        };
        if absorb_stack(world, pos, hopper, id, stack) {
            return true;
        }
    }
    false
}

/// `entityInside` 走的 `tryMoveItems`：先往外送，再只吸正在碰漏斗的这一件。
///
/// `tryMoveItems` from `entityInside`: eject first, then pull in only the entity that is touching.
fn try_move_touching(
    world: &mut World,
    pos: BlockPos,
    hopper: &mut HopperEntity,
    item: &mut Entity,
) {
    if hopper.is_on_cooldown() {
        return;
    }
    if !world.block_state(pos).get(ENABLED) {
        return;
    }
    let mut changed = false;
    let mut own = own_slots(world, pos);
    if !own.iter().all(ItemStack::is_empty) {
        changed = eject_items(world, pos, hopper, &mut own);
    }
    if !inventory_full(&own) && !item.removed && intersects_suck_box(item, pos) {
        let stack = item
            .ground()
            .map(|ground| ground.stack.clone())
            .unwrap_or_else(ItemStack::empty);
        if !stack.is_empty() {
            changed |= absorb_held(world, pos, hopper, item, stack);
        }
    }
    if changed {
        hopper.set_cooldown(MOVE_ITEM_SPEED);
        set_changed(world, pos);
    }
}

/// `addItem(hopper, itemEntity)`。整堆吸完才返回 true，并丢掉实体。
///
/// `addItem(hopper, itemEntity)`. Returns true only when the whole stack is taken, and then discards it.
fn absorb_stack(
    world: &mut World,
    pos: BlockPos,
    hopper: &mut HopperEntity,
    id: i32,
    stack: ItemStack,
) -> bool {
    // 世界方块事件（Paper 的 `InventoryPickupItemEvent`）拒绝时这一件不吸，接着看下一件。
    // A vetoed pickup skips this item entity and moves on to the next.
    if world.vetoes_pickup(pos, None, id, &stack) {
        return false;
    }
    let added = insert_into_hopper(world, pos, hopper, stack);
    let Some(added) = added else {
        return false;
    };
    let absorbed = added.remaining.is_empty();
    world.with_entity_mut(id, &mut |entity| {
        if let Some(item) = entity.ground_mut() {
            item.stack = added.remaining.clone();
        }
        if absorbed {
            entity.discard();
        }
    });
    if absorbed {
        world.remove_entity(id);
    }
    absorbed
}

fn absorb_held(
    world: &mut World,
    pos: BlockPos,
    hopper: &mut HopperEntity,
    item: &mut Entity,
    stack: ItemStack,
) -> bool {
    if world.vetoes_pickup(pos, None, item.id, &stack) {
        return false;
    }
    let added = insert_into_hopper(world, pos, hopper, stack);
    let Some(added) = added else {
        return false;
    };
    let absorbed = added.remaining.is_empty();
    if let Some(ground) = item.ground_mut() {
        ground.stack = added.remaining;
    }
    if absorbed {
        item.discard();
    }
    absorbed
}

fn insert_into_hopper(
    world: &mut World,
    pos: BlockPos,
    hopper: &mut HopperEntity,
    stack: ItemStack,
) -> Option<Added> {
    let added = world.silent_container(pos, &mut |container| {
        add_item(container, stack.clone(), None)
    })?;
    // 空漏斗吃进第一件时，`tryMoveInItem` 自己把冷却设成 8。来源不是漏斗，不减 1。
    // An empty hopper sets its own cooldown to 8 on the first insert. The source is not a hopper.
    if added.was_empty && !hopper.is_on_custom_cooldown() {
        hopper.set_cooldown(MOVE_ITEM_SPEED);
    }
    Some(added)
}

/// `getSlots` 加 `isFullContainer`：这些槽都有东西并且都到了堆叠上限。
fn is_full_container(container: &dyn Container, direction: Option<Direction>) -> bool {
    (0..face_slot_count(container, direction)).all(|index| {
        let stack = container.get(face_slot(container, direction, index));
        stack.count >= item_max(&stack)
    })
}

/// `getSlots` 有几个：`WorldlyContainer` 按面取，否则整张表。
fn face_slot_count(container: &dyn Container, direction: Option<Direction>) -> usize {
    match direction {
        Some(direction) if container.is_worldly() => container
            .slots_for_face(direction)
            .map_or(0, <[usize]>::len),
        _ => container.size(),
    }
}

/// `getSlots` 的第 `index` 个。每种容器一个面有哪些槽是固定的，不随内容变。
///
/// The `index`-th of `getSlots`. The slots a face exposes never depend on the contents.
fn face_slot(container: &dyn Container, direction: Option<Direction>, index: usize) -> usize {
    match direction {
        Some(direction) if container.is_worldly() => container
            .slots_for_face(direction)
            .map_or(index, |slots| slots[index]),
        _ => index,
    }
}

/// `canPlaceItemInContainer`。
fn can_place_item_in_container(
    container: &dyn Container,
    stack: &ItemStack,
    slot: usize,
    direction: Option<Direction>,
) -> bool {
    container.can_place_item(slot, stack)
        && !(container.is_worldly()
            && !container.can_place_item_through_face(slot, stack, direction))
}

/// `canTakeItemFromContainer`。`into` 是目标容器的槽位，`into_max` 是它的 `getMaxStackSize()`。
///
/// `canTakeItemFromContainer`. `into` is the destination container's slots and `into_max` is
/// its `getMaxStackSize()`.
fn can_take_item_from_container(
    container: &dyn Container,
    stack: &ItemStack,
    slot: usize,
    direction: Direction,
    into: &[ItemStack],
    into_max: i32,
) -> bool {
    container.can_take_item_into(slot, stack, into, into_max)
        && !(container.is_worldly()
            && !container.can_take_item_through_face(slot, stack, direction))
}

/// `canMergeItems`。
fn can_merge_items(current: &ItemStack, moving: &ItemStack) -> bool {
    current.count <= item_max(current) && same_item_same_components(current, moving)
}

/// `addItem` 的结果。
pub struct Added {
    /// 没放进去、还拿在手上的那一堆。空表示全部放进去了。
    pub remaining: ItemStack,
    /// 目标容器原来整个是空的。往空漏斗里放东西时决定冷却。
    pub was_empty: bool,
}

/// 官方 `HopperBlockEntity.addItem(from, container, stack, direction)`。
///
/// 冷却要用到的来源信息在调用方手里，这里只负责把物品放进目标容器。
pub fn add_item(
    container: &mut dyn Container,
    stack: ItemStack,
    direction: Option<Direction>,
) -> Added {
    let mut remaining = stack;
    let mut was_empty = false;
    for index in 0..face_slot_count(container, direction) {
        if remaining.is_empty() {
            break;
        }
        let slot = face_slot(container, direction, index);
        let inserted = try_move_in_item(container, remaining, slot, direction);
        was_empty |= inserted.was_empty && inserted.success;
        remaining = inserted.remaining;
    }
    Added {
        remaining,
        was_empty,
    }
}

/// `tryMoveInItem` 的结果。
struct Moved {
    remaining: ItemStack,
    success: bool,
    was_empty: bool,
}

/// 官方 `HopperBlockEntity.tryMoveInItem`：往一格放，返回没放进去的部分。
fn try_move_in_item(
    container: &mut dyn Container,
    mut stack: ItemStack,
    slot: usize,
    direction: Option<Direction>,
) -> Moved {
    let current = container.get(slot);
    let mut success = false;
    let mut was_empty = false;
    if can_place_item_in_container(container, &stack, slot, direction) {
        was_empty = container.is_empty();
        if current.is_empty() {
            container.set(slot, stack.clone());
            stack = ItemStack::empty();
            success = true;
        } else if can_merge_items(&current, &stack) {
            let space = item_max(&stack) - current.count;
            let count = stack.count.min(space);
            stack.count -= count;
            if stack.count <= 0 {
                stack = ItemStack::empty();
            }
            let mut merged = current;
            merged.count += count;
            container.set(slot, merged);
            success = count > 0;
        }
    }
    Moved {
        remaining: stack,
        success,
        was_empty,
    }
}

/// `BlockEntity.setChanged`：内容变了，记下变化并告诉旁边和隔一格的比较器。
///
/// 双箱的 `CompoundContainer.setChanged` 两半都通知，所以位置由 [`Level::container_positions`]
/// 按合并后的容器给出；每一半用自己那一格的状态，和官方一样。
///
pub fn set_changed(world: &mut World, pos: BlockPos) {
    let state = world.block_state(pos);
    if state.is_a(BlockAncestor::ChestBlock) {
        for changed in world.container_positions(pos) {
            let state = world.block_state(changed);
            half_changed(world, changed, state);
        }
    } else {
        half_changed(world, pos, state);
    }
}

/// [`set_changed`] 的其中一格。
fn half_changed(world: &mut World, changed: BlockPos, state: BlockState) {
    if state.is_air() {
        return;
    }
    // 堆肥桶的容器不是方块实体：官方 `InputContainer` / `OutputContainer` 的 `setChanged`
    // 只加层或清空，不通知比较器，等级变化引起的通知走的是 `setBlock`。漏斗取骨粉后的
    // 第二次 `setChanged` 见 [`crate::composter::source_changed_again`]。
    // A composter's container is not a block entity: vanilla `InputContainer` /
    // `OutputContainer.setChanged` only adds a layer or empties it and notifies no
    // comparator; level changes reach comparators through `setBlock`. The second
    // `setChanged` after a hopper takes the bone meal is
    // [`crate::composter::source_changed_again`].
    if state.is_a(BlockAncestor::ComposterBlock) {
        return;
    }
    // `ShelfBlockEntity.setChanged()` 发无源的 `BLOCK_ACTIVATE`，受影响状态是架子本身。
    // `ShelfBlockEntity.setChanged()` emits sourceless `BLOCK_ACTIVATE` with the shelf state.
    if state.is_a(BlockAncestor::ShelfBlock) {
        world.game_event_at_block(
            crate::game_event::GameEvent::BlockActivate,
            changed,
            None,
            Some(state),
        );
    }
    world.update_neighbour_for_output_signal(changed, state.block());
}

/// 物品没变的安静刻通知。只给证明测试用：那个开关能省掉这次通知，
/// 用来逐刻比较效果和包，见 `block_entity_sleep` 的证明测试。
///
/// The quiet, item-unchanged notification. Only used by the proof test that
/// switches it off to compare effects and packets tick by tick.
pub(crate) fn quiet_set_changed(world: &mut World, pos: BlockPos, quiet_only: bool) {
    #[cfg(test)]
    if quiet_only && !crate::block_entity_sleep::quiet_changed_enabled() {
        return;
    }
    let _ = quiet_only;
    set_changed(world, pos);
}

#[cfg(test)]
mod tests {
    use mc_bamboo_data::{blocks, items};

    use super::*;
    use crate::{BlockState, BlockTicks, state::ENABLED, testing::TestLevel};

    const POS: BlockPos = BlockPos::new(0, 64, 0);

    fn empty(count: usize) -> Vec<ItemStack> {
        vec![ItemStack::empty(); count]
    }

    fn hopper_with_ten_dirt() -> Vec<ItemStack> {
        let mut slots = empty(5);
        slots[0] = ItemStack::new(items::DIRT, 10);
        slots
    }

    /// 放好一格漏斗和它的方块实体。
    fn placed_hopper<'a>(
        level: &'a mut TestLevel,
        ticks: &'a mut BlockTicks,
        pos: BlockPos,
    ) -> World<'a> {
        level.set(pos, BlockState(blocks::HOPPER));
        let mut world = World::new(level, ticks);
        world.set_block_entity(Box::new(HopperEntity::new(pos)));
        world
    }

    fn slot(world: &mut World, pos: BlockPos, index: usize) -> ItemStack {
        query(world, pos, &mut |container| container.get(index)).expect("这一格应该是容器")
    }

    fn cooldown(world: &World, pos: BlockPos) -> i32 {
        world
            .block_entity::<HopperEntity>(pos)
            .expect("漏斗实体应该还在")
            .cooldown_time()
    }

    #[test]
    fn rejected_pull_replays_only_after_drawing_and_checking_both_inventories() {
        use crate::{entity::minecart::MinecartKind, random::LegacyRandom};
        use mc_bamboo_core::Vec3;
        use mc_bamboo_data::registries::entity_type as ids;

        for boat in [true, false] {
            let mut level = TestLevel::new();
            let mut ticks = BlockTicks::new();
            level.set(POS, BlockState(blocks::HOPPER));
            level.set_container(POS, vec![ItemStack::new(items::BREAD, 1); 5]);
            let mut world = World::new(&mut level, &mut ticks);
            let mut hopper = HopperEntity::new(POS);
            let center = Vec3::new(0.5, 65.0625, 0.5);
            let mut source = if boat {
                Entity::boat(ids::OAK_CHEST_BOAT, center)
            } else {
                Entity::minecart(MinecartKind::Chest, center)
            };
            entity_container_slots(&mut source)
                .unwrap()
                .set(26, ItemStack::new(items::APPLE, 3));
            let uid = world.spawn_entity(source);
            let rng = LegacyRandom::from_raw_seed(world.random().seed());
            for _ in 0..2 {
                assert_eq!(
                    suck_from_entity_container(&mut world, POS, &mut hopper),
                    Some(false)
                );
                rng.next_int(1);
                assert_eq!(world.random().seed(), rng.seed());
                assert!(hopper.rejected_pull.is_some());
            }
            let (result, count) = crate::alloc_count::allocations(|| {
                suck_from_entity_container(&mut world, POS, &mut hopper)
            });
            assert_eq!(result, Some(false));
            let limit = if cfg!(debug_assertions) { 3 } else { 1 };
            assert!(count <= limit, "{count} allocations during replay");
            world.with_listed_entity_mut(uid, &mut |e| {
                entity_container_slots(e)
                    .unwrap()
                    .set(0, ItemStack::new(items::BREAD, 1));
            });
            assert_eq!(
                suck_from_entity_container(&mut world, POS, &mut hopper),
                Some(true)
            );
            assert!(vehicle_items(&world, uid).unwrap()[0].is_empty());
            assert_eq!(slot(&mut world, POS, 0).count, 2);
            assert_eq!(
                suck_from_entity_container(&mut world, POS, &mut hopper),
                Some(false)
            );
            world.silent_container(POS, &mut |c| c.set(1, ItemStack::empty()));
            assert_eq!(
                suck_from_entity_container(&mut world, POS, &mut hopper),
                Some(true)
            );
            assert_eq!(slot(&mut world, POS, 1), ItemStack::new(items::APPLE, 1));
            assert_eq!(vehicle_items(&world, uid).unwrap()[26].count, 2);
        }
    }

    /// 有插件监听物品搬运时不重放失败的抽取记录：每次试抽都先问监听方。
    ///
    /// With an item move listener a failed pull is not replayed from its record:
    /// every attempt asks the listener first.
    #[test]
    fn rejected_pulls_still_ask_item_move_listeners() {
        use crate::{
            block_hooks::{BlockChange, MOVE},
            entity::{
                hooks::{BlockHooks, EntityEvent, EntityHooks, Subject},
                minecart::MinecartKind,
            },
            level::LevelEntities,
        };
        use mc_bamboo_core::Vec3;
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        #[derive(Default)]
        struct Heard(AtomicUsize);
        impl BlockHooks for Heard {
            fn entity_event(&self, _: Subject, _: EntityEvent<'_>) -> bool {
                false
            }
            fn block_change(&self, _: &World<'_>, change: BlockChange<'_>) -> bool {
                if matches!(change, BlockChange::Move(_)) {
                    self.0.fetch_add(1, Ordering::Relaxed);
                }
                false
            }
        }

        let mut level = TestLevel::new();
        let heard = Arc::new(Heard::default());
        level.entities_table_mut().hooks = EntityHooks::new(0, heard.clone()).with_blocks(MOVE);
        let mut ticks = BlockTicks::new();
        level.set(POS, BlockState(blocks::HOPPER));
        level.set_container(POS, vec![ItemStack::new(items::BREAD, 1); 5]);
        let mut world = World::new(&mut level, &mut ticks);
        let mut hopper = HopperEntity::new(POS);
        let mut source = Entity::minecart(MinecartKind::Chest, Vec3::new(0.5, 65.0625, 0.5));
        entity_container_slots(&mut source)
            .unwrap()
            .set(26, ItemStack::new(items::APPLE, 3));
        world.spawn_entity(source);
        for asked in 1..=3 {
            assert_eq!(
                suck_from_entity_container(&mut world, POS, &mut hopper),
                Some(false)
            );
            assert_eq!(heard.0.load(Ordering::Relaxed), asked);
        }
    }

    /// 存档和插件写得进任何冷却值；最小的再减一照 Java 绕回去，不能让服务器停下来。
    ///
    /// A save or a plugin can hold any cooldown; one less than the smallest wraps as in Java
    /// instead of taking the server down.
    #[test]
    fn the_smallest_cooldown_wraps_like_java() {
        let mut level = TestLevel::new();
        let mut ticks = BlockTicks::new();
        level.set(POS, BlockState(blocks::HOPPER));
        let mut world = World::new(&mut level, &mut ticks);
        let mut hopper = HopperEntity::new(POS);
        hopper.set_cooldown_from_archive(i32::MIN);
        world.set_block_entity(Box::new(hopper));
        world.tick_block_entities();
        assert_eq!(cooldown(&world, POS), i32::MAX);
    }

    #[test]
    fn a_hopper_ejects_one_item_then_waits_eight_ticks() {
        let below = POS.below();
        let mut level = TestLevel::new();
        level.set(below, BlockState(blocks::CHEST));
        level.set_container(POS, hopper_with_ten_dirt());
        level.set_container(below, empty(27));
        let mut ticks = BlockTicks::new();
        let mut world = placed_hopper(&mut level, &mut ticks, POS);

        world.tick_block_entities();
        assert_eq!(slot(&mut world, below, 0), ItemStack::new(items::DIRT, 1));
        assert_eq!(slot(&mut world, POS, 0), ItemStack::new(items::DIRT, 9));
        assert_eq!(cooldown(&world, POS), MOVE_ITEM_SPEED);

        // 冷却 8 刻：第 2 到第 8 刻都不动，第 9 刻再送一个。
        for now in 1..8 {
            world.ticks_mut().set_time(now);
            world.tick_block_entities();
        }
        assert_eq!(slot(&mut world, below, 0), ItemStack::new(items::DIRT, 1));
        world.ticks_mut().set_time(8);
        world.tick_block_entities();
        assert_eq!(slot(&mut world, below, 0), ItemStack::new(items::DIRT, 2));
        assert_eq!(slot(&mut world, POS, 0), ItemStack::new(items::DIRT, 8));
    }

    #[test]
    fn a_locked_hopper_does_nothing() {
        let below = POS.below();
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::HOPPER).with(ENABLED, false));
        level.set(below, BlockState(blocks::CHEST));
        level.set_container(POS, hopper_with_ten_dirt());
        level.set_container(below, empty(27));
        let mut ticks = BlockTicks::new();
        let mut world = World::new(&mut level, &mut ticks);
        world.set_block_entity(Box::new(HopperEntity::new(POS)));

        world.tick_block_entities();
        assert!(slot(&mut world, below, 0).is_empty());
        assert_eq!(slot(&mut world, POS, 0), ItemStack::new(items::DIRT, 10));
    }

    #[test]
    fn a_hopper_sucks_one_item_from_the_container_above() {
        let above = POS.above();
        let mut level = TestLevel::new();
        level.set(above, BlockState(blocks::CHEST));
        level.set_container(POS, empty(5));
        let mut chest = empty(27);
        chest[3] = ItemStack::new(items::DIRT, 5);
        level.set_container(above, chest);
        let mut ticks = BlockTicks::new();
        let mut world = placed_hopper(&mut level, &mut ticks, POS);

        world.tick_block_entities();
        assert_eq!(slot(&mut world, POS, 0), ItemStack::new(items::DIRT, 1));
        assert_eq!(slot(&mut world, above, 3), ItemStack::new(items::DIRT, 4));
    }

    /// 从上面的漏斗吸东西时，官方先通知吸进来的漏斗旁边的比较器（`tryMoveInItem` 的
    /// `setChanged`），再通知上面那个（`tryTakeInItemFromSlot` 的 `setChanged`）：漏斗的
    /// `removeItem` 不像箱子那样自己先 `setChanged`。两个比较器排刻的先后要跟着这个顺序。
    ///
    /// Pulling from a hopper above, vanilla first tells the comparator beside the receiving
    /// hopper (`setChanged` in `tryMoveInItem`), then the one above (`setChanged` in
    /// `tryTakeInItemFromSlot`): a hopper's `removeItem` does not call `setChanged` first the way
    /// a chest's does. The two comparator ticks must queue in that order.
    #[test]
    fn sucking_from_a_hopper_tells_the_receiving_comparator_first() {
        let above = POS.above();
        let upper_comparator = above.west();
        let lower_comparator = POS.east();
        let mut level = TestLevel::new();
        level.set(POS.west(), BlockState(blocks::STONE));
        level.set(lower_comparator.below(), BlockState(blocks::STONE));
        level.set(
            upper_comparator,
            BlockState(blocks::COMPARATOR).with(crate::state::HORIZONTAL_FACING, Direction::East),
        );
        level.set(
            lower_comparator,
            BlockState(blocks::COMPARATOR).with(crate::state::HORIZONTAL_FACING, Direction::West),
        );
        level.set(
            above,
            BlockState(blocks::HOPPER).with(FACING_HOPPER, Direction::East),
        );
        let mut upper = empty(5);
        upper[0] = ItemStack::new(items::STONE, 2);
        level.set_container(above, upper);
        level.set_container(POS, empty(5));
        let mut ticks = BlockTicks::new();
        let mut world = placed_hopper(&mut level, &mut ticks, POS);
        world.set_block_entity(Box::new(HopperEntity::new(above)));

        world.tick_block_entities();
        assert_eq!(slot(&mut world, POS, 0), ItemStack::new(items::STONE, 1));
        let order: Vec<BlockPos> = ticks.pending().map(|tick| tick.pos).collect();
        assert_eq!(order, vec![lower_comparator, upper_comparator]);
    }

    #[test]
    fn a_full_hopper_does_not_suck() {
        let above = POS.above();
        let mut level = TestLevel::new();
        level.set(above, BlockState(blocks::CHEST));
        level.set_container(POS, vec![ItemStack::new(items::STONE, 64); 5]);
        let mut chest = empty(27);
        chest[0] = ItemStack::new(items::DIRT, 5);
        level.set_container(above, chest);
        let mut ticks = BlockTicks::new();
        let mut world = placed_hopper(&mut level, &mut ticks, POS);

        world.tick_block_entities();
        assert_eq!(slot(&mut world, above, 0), ItemStack::new(items::DIRT, 5));
    }

    #[test]
    fn the_comparator_reads_the_hopper_contents() {
        let mut level = TestLevel::new();
        level.set(POS, BlockState(blocks::HOPPER));
        let mut slots = empty(5);
        slots[0] = ItemStack::new(items::STONE, 64);
        level.set_container(POS, slots);
        let mut ticks = BlockTicks::new();
        let world = World::new(&mut level, &mut ticks);

        // 5 格里的 1 摞满石头：1/5 * 14 = 2.8，向下取整再加一。
        assert_eq!(
            world
                .block_state(POS)
                .analog_output_signal(&world, POS, Direction::Up),
            3
        );
    }

    /// 照官方 `HopperBlockEntity` 字面写的一份搬运，只认漏斗和箱子：和真正的实现比对用。
    ///
    /// Vanilla's `HopperBlockEntity` transfer to the letter for hoppers and chests only; the
    /// reference the real implementation is compared against.
    struct Model {
        cells: Vec<ModelCell>,
    }

    struct ModelCell {
        pos: BlockPos,
        /// 漏斗的朝向，箱子是 `None`。
        facing: Option<Direction>,
        slots: Vec<ItemStack>,
        cooldown: i32,
        ticked: i64,
    }

    impl Model {
        fn at(&self, pos: BlockPos) -> Option<usize> {
            self.cells.iter().position(|cell| cell.pos == pos)
        }

        fn tick(&mut self, now: i64) {
            for index in 0..self.cells.len() {
                let Some(facing) = self.cells[index].facing else {
                    continue;
                };
                self.cells[index].cooldown -= 1;
                self.cells[index].ticked = now;
                if self.cells[index].cooldown > 0 {
                    continue;
                }
                self.cells[index].cooldown = 0;
                let mut changed = false;
                if !self.cells[index].slots.iter().all(ItemStack::is_empty) {
                    let to = self.at(self.cells[index].pos.relative(facing));
                    changed = to.is_some_and(|to| self.move_one(index, to));
                }
                let full = self.cells[index]
                    .slots
                    .iter()
                    .all(|stack| !stack.is_empty() && stack.count == item_max(stack));
                if !full && let Some(above) = self.at(self.cells[index].pos.above()) {
                    changed |= self.move_one(above, index);
                }
                if changed {
                    self.cells[index].cooldown = 8;
                }
            }
        }

        /// 从 `from` 的第一格起，找到第一个放得进 `to` 的，搬一个。
        fn move_one(&mut self, from: usize, to: usize) -> bool {
            for slot in 0..self.cells[from].slots.len() {
                let mut one = self.cells[from].slots[slot].clone();
                if one.is_empty() {
                    continue;
                }
                one.count = 1;
                let was_empty = self.cells[to].slots.iter().all(ItemStack::is_empty);
                let target = &mut self.cells[to].slots;
                let Some(into) = (0..target.len()).find(|&into| {
                    target[into].is_empty()
                        || same_item_same_components(&target[into], &one)
                            && target[into].count < item_max(&one)
                }) else {
                    continue;
                };
                if target[into].is_empty() {
                    target[into] = one;
                } else {
                    target[into].count += 1;
                }
                let left = &mut self.cells[from].slots[slot];
                left.count -= 1;
                if left.count == 0 {
                    *left = ItemStack::empty();
                }
                if was_empty && self.cells[to].facing.is_some() && self.cells[to].cooldown <= 8 {
                    let later = self.cells[from].facing.is_some()
                        && self.cells[to].ticked >= self.cells[from].ticked;
                    self.cells[to].cooldown = 8 - i32::from(later);
                }
                return true;
            }
            false
        }
    }

    /// 随机搭的漏斗和箱子一起跑，每一刻每一格都和照官方写的 [`Model`] 一样。一次搬运只抄一次
    /// 自己的五格、一次访问挑出要拿的那格，都不能改变先送后吸、挑哪一格和冷却。
    ///
    /// Random hoppers and chests match [`Model`] slot by slot every tick: copying the five
    /// slots once per transfer and picking the offer in one visit must not change the
    /// push-then-pull order, the chosen slot or the cooldowns.
    #[test]
    fn random_hopper_networks_match_vanillas_transfer() {
        use crate::random::LegacyRandom;

        let random = LegacyRandom::new(20_261_222);
        let kinds = [items::DIRT, items::STONE, items::ENDER_PEARL, items::BUCKET];
        let (mut moved, mut full_hoppers) = (0, 0);
        for round in 0..200 {
            let mut level = TestLevel::new();
            let mut cells = Vec::new();
            // 三种装法：零星几格、半满、塞满只差一点。
            // Three fills: sparse, half full and packed to the brim.
            let fill = [15, 55, 92][round % 3];
            for at in 0..27 {
                let pos = BlockPos::new(at % 3, 64 + at / 9, at / 3 % 3);
                let roll = random.next_int(100);
                if roll >= 85 {
                    continue;
                }
                let (facing, size) = if roll < 65 {
                    let facings = [
                        Direction::Down,
                        Direction::North,
                        Direction::South,
                        Direction::West,
                        Direction::East,
                    ];
                    (Some(facings[random.next_int(5) as usize]), 5)
                } else {
                    (None, 27)
                };
                let slots: Vec<ItemStack> = (0..size)
                    .map(|_| {
                        if random.next_int(100) >= fill {
                            return ItemStack::empty();
                        }
                        let mut stack =
                            ItemStack::new(kinds[random.next_int(kinds.len() as i32) as usize], 1);
                        let max = item_max(&stack);
                        stack.count = if random.next_int(3) == 0 {
                            1 + random.next_int(max)
                        } else {
                            max
                        };
                        stack
                    })
                    .collect();
                level.set(
                    pos,
                    match facing {
                        Some(facing) => BlockState(blocks::HOPPER)
                            .with(ENABLED, true)
                            .with(FACING_HOPPER, facing),
                        None => BlockState(blocks::CHEST),
                    },
                );
                level.set_container(pos, slots.clone());
                cells.push(ModelCell {
                    pos,
                    facing,
                    slots,
                    cooldown: -1,
                    ticked: 0,
                });
            }
            let mut model = Model { cells };
            let mut ticks = BlockTicks::new();
            let mut world = World::new(&mut level, &mut ticks);
            for cell in &model.cells {
                if cell.facing.is_some() {
                    world.set_block_entity(Box::new(HopperEntity::new(cell.pos)));
                }
            }
            for now in 1..=60 {
                world.ticks_mut().set_time(now);
                world.tick_block_entities();
                let before: Vec<_> = model.cells.iter().map(|cell| cell.slots.clone()).collect();
                model.tick(now);
                for (cell, before) in model.cells.iter().zip(before) {
                    let slots = query(&mut world, cell.pos, &mut |container| {
                        (0..container.size())
                            .map(|slot| container.get(slot))
                            .collect::<Vec<_>>()
                    })
                    .expect("这一格应该是容器");
                    assert_eq!(slots, cell.slots, "round {round} tick {now} {:?}", cell.pos);
                    moved += usize::from(cell.slots != before);
                    full_hoppers += usize::from(
                        cell.facing.is_some()
                            && slots.iter().all(|stack| stack.count == item_max(stack)),
                    );
                }
            }
        }
        // 真的搬了东西，也真的遇到过装满的漏斗，比对才有意义。
        // Items did move and full hoppers did occur, or the comparison means nothing.
        assert!(
            moved > 5_000 && full_hoppers > 1_000,
            "{moved} {full_hoppers}"
        );
    }
}
