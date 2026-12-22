//! 玩家丢掉和捡起地上的物品。官方 `Player.drop`、`LivingEntity.createItemStackToDrop` 和 `ItemEntity.playerTouch`。
//!
//! 丢出时的朝向和散开用玩家自己的随机源。物品实体构造时还会用它自己的随机源取朝向和初速度，
//! 随后被这里算出来的速度盖掉。
//!
//! Throwing uses the player's own random source. The item entity also draws its facing and
//! initial velocity from its own random source, and this module then overwrites that velocity.

use mc_bamboo_blocks::{
    World,
    entity::{ENTITY_RANDOM_SEED, Entity, JavaRandom},
};
use mc_bamboo_core::{Vec3, jmath, mth};
use mc_bamboo_protocol::{
    item::ItemStack,
    packet::play::{GameEvent, GameMode},
};

use crate::{
    entity_tracking,
    inbound::PlayerId,
    inventory::{self, Inventory},
    links,
    player::Player,
    region::Region,
    stats::{Stat, StatKind},
};

/// `TickThrottler(20, 1480)` 的阈值。创造模式把物品拖出界面时用。
const CREATIVE_DROP_THRESHOLD: i32 = 1480;
const CREATIVE_DROP_STEP: i32 = 20;

/// 每 tick 给创造模式丢弃限流减 1。
///
/// Decrements the creative-drop throttle once per tick.
pub(crate) fn tick_drop_throttle(region: &mut Region) {
    for player in region.players.values_mut() {
        if player.drop_spam > 0 {
            player.drop_spam -= 1;
        }
    }
}

/// Q 和 Ctrl+Q。旁观模式什么也不丢。空着手再按一次也不取随机数。
///
/// Q and Ctrl+Q. Spectators drop nothing. An empty hand draws no random numbers.
pub(crate) fn drop_held(region: &mut Region, id: PlayerId, all: bool) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    if player.game_mode == GameMode::Spectator {
        return;
    }
    let slot = player.inventory.hand_slot(mc_bamboo_core::Hand::Main);
    let selected = player.inventory.slots[slot].clone();
    if selected.is_empty() {
        return;
    }
    let amount = if all { selected.count } else { 1 };
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::ITEM_DROP) != 0
        && crate::plugin::drop_item(region, id, selected.item, amount)
    {
        if let Some(p) = region.players.get_mut(&id) {
            inventory::send_slot(p, &mut region.links, slot);
        }
        return;
    }
    let mut removed = selected.clone();
    removed.count = amount;
    if let Some(player) = region.players.get_mut(&id) {
        let stack = &mut player.inventory.slots[slot];
        stack.count -= amount;
        if stack.count <= 0 {
            *stack = ItemStack::empty();
            stop_emptied_use(player);
        }
    }
    throw_from_hand(region, id, removed);
}

/// `ServerPlayer.drop(boolean)` 的 `if (useItem.isEmpty()) stopUsingItem()`：正在用的是主手
/// 这一堆、又被整堆丢光时，官方的 `useItem` 就是这个被扣空的栈，停用不发
/// `ITEM_INTERACT_FINISH`（空栈没有 `use_effects`）。用副手的东西不受影响。
///
/// `if (useItem.isEmpty()) stopUsingItem()` in `ServerPlayer.drop(boolean)`: when the stack
/// in use is the main-hand one and the drop emptied it, vanilla's `useItem` is that emptied
/// stack, so use stops without `ITEM_INTERACT_FINISH` (an empty stack has no `use_effects`).
/// An off-hand use is untouched.
fn stop_emptied_use(player: &mut crate::player::Player) {
    let main = mc_bamboo_core::Hand::Main;
    if player
        .use_item
        .as_ref()
        .is_some_and(|using| using.hand == main)
    {
        player.use_item = None;
        player.sync.metadata_dirty = true;
    }
    if player
        .weapon_use
        .as_ref()
        .is_some_and(|using| using.hand == main)
    {
        player.weapon_use = None;
        player.sync.metadata_dirty = true;
    }
}

/// 创造模式把物品拖出界面。限流没过才生成实体。
///
/// Creative mode dragging a stack outside the screen. An entity is spawned only under the throttle.
pub(crate) fn creative_drop_outside(
    region: &mut Region,
    id: PlayerId,
    slot: i16,
    stack: ItemStack,
) {
    if stack.is_empty() {
        return;
    }
    {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        if player.game_mode != GameMode::Creative || player.drop_spam >= CREATIVE_DROP_THRESHOLD {
            return;
        }
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::INVENTORY_CREATIVE) != 0
            && crate::plugin::inventory_creative(
                &mut region.plugins,
                region.global.time.0,
                player,
                slot,
                &stack,
            )
        {
            return;
        }
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::ITEM_DROP) != 0
            && crate::plugin::drop_stack(
                &mut region.plugins,
                region.global.time.0,
                player,
                stack.item,
                stack.count,
            )
        {
            return;
        }
        player.drop_spam += CREATIVE_DROP_STEP;
    }
    throw_from_hand(region, id, stack);
}

/// 官方 `ServerPlayer.drop(stack, thrownFromHand = true, ...)`：玩家自己丢出去的（Q、菜单里
/// 丢、创造模式拖出界面、收纳袋倒出）。生成实体之后记 `ITEM_DROPPED`（数量是这一堆的个数）
/// 和 `DROP`。背包放不下掉出来的走 [`spawn_throw`]，不记统计。
///
/// Official `ServerPlayer.drop(stack, thrownFromHand = true, ...)`: a stack the player
/// threw (Q, a menu throw, a creative drag outside, a bundle emptied). After the entity
/// spawns it awards `ITEM_DROPPED` by the stack count and `DROP`. Stacks that fall out
/// because the inventory is full go through [`spawn_throw`] and award nothing.
pub(crate) fn throw_from_hand(region: &mut Region, id: PlayerId, stack: ItemStack) {
    if stack.is_empty() {
        return;
    }
    let (item, count) = (stack.item, stack.count);
    spawn_thrown(region, id, stack, true);
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let stats = &mut player.item_use_stats;
    stats.award(Stat::new(StatKind::Dropped, item), count);
    stats.award_custom(mc_bamboo_data::registries::custom_stat::DROP, 1);
}

/// 菜单里丢出，以及背包放不下时丢出。速度公式和 Q 一样。
///
/// A menu throw, or a stack that no longer fits. The velocity formula matches Q.
pub(crate) fn spawn_throw(region: &mut Region, id: PlayerId, stack: ItemStack) {
    spawn_thrown(region, id, stack, false);
}

/// `LivingEntity.createItemStackToDrop(stack, false, thrownFromHand)`：亲手扔出的才
/// `setThrower(this)`。
///
/// `LivingEntity.createItemStackToDrop(stack, false, thrownFromHand)`: only a hand throw
/// runs `setThrower(this)`.
fn spawn_thrown(region: &mut Region, id: PlayerId, stack: ItemStack, from_hand: bool) {
    if stack.is_empty() {
        return;
    }
    let (position, delta, uuid) = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        (
            throw_position(player),
            throw_delta(player),
            *player.uuid.as_bytes(),
        )
    };
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    let mut thrown = Entity::ground_item(position, stack);
    if from_hand && let mc_bamboo_blocks::entity::EntityKind::Item(ground) = &mut thrown.kind {
        ground.thrower = Some(uuid);
    }
    let entity_id = world.spawn_entity(thrown);
    world.with_entity_mut(entity_id, &mut |entity| {
        mc_bamboo_blocks::entity::set_throw_velocity(entity, delta);
    });
}

/// `LivingEntity.createItemStackToDrop(stack, false, false)` 的出手位置和速度：速度从玩家随机源
/// 取 4 个数。实体由 [`spawn_tossed`] 生成；分成两步是因为玩家和生成实体的那一份 `Region`
/// 可以不是同一份（命令合池时别的维度的玩家借在当前那一份里）。
///
/// The release position and velocity of `LivingEntity.createItemStackToDrop(stack, false,
/// false)`; the velocity draws 4 numbers from the player's random source. [`spawn_tossed`]
/// spawns the entity; the two steps are separate because the player and the `Region` share
/// the entity goes into may differ (a pooled command lends other dimensions' players into
/// the current share).
pub(crate) fn toss(player: &mut Player) -> (Vec3, Vec3) {
    (throw_position(player), throw_delta(player))
}

/// 把 [`toss`] 算好的一件掉落生成到 `region`，生成之后用 `edit` 改它（`GiveCommand` 的捡起延迟、
/// 指定捡起者和假物品）。空堆不生成，和 `createItemStackToDrop` 返回 `null` 一样。
///
/// Spawn one drop worked out by [`toss`] into `region`, then let `edit` change it
/// (`GiveCommand`'s pickup delay, pickup target and fake item). An empty stack spawns
/// nothing, as `createItemStackToDrop` returns `null`.
pub(crate) fn spawn_tossed(
    region: &mut Region,
    (position, delta): (Vec3, Vec3),
    stack: ItemStack,
    edit: impl FnOnce(&mut mc_bamboo_blocks::entity::GroundItem),
) {
    if stack.is_empty() {
        return;
    }
    let (mut level, ticks) = region.block_level();
    let mut world = World::new(&mut level, ticks);
    let entity_id = world.spawn_entity(Entity::ground_item(position, stack));
    let mut edit = Some(edit);
    world.with_entity_mut(entity_id, &mut |entity| {
        mc_bamboo_blocks::entity::set_throw_velocity(entity, delta);
        if let mc_bamboo_blocks::entity::EntityKind::Item(item) = &mut entity.kind
            && let Some(edit) = edit.take()
        {
            edit(item);
        }
    });
}

/// `ItemEntity.setNeverPickUp` 的捡起延迟。
///
/// The pickup delay of `ItemEntity.setNeverPickUp`.
const NEVER_PICK_UP: i32 = 32767;

/// `ItemEntity.makeFakeItem` 给的年龄：下一次 `tick` 加到 6000 就消失。
///
/// The age `ItemEntity.makeFakeItem` sets: the next `tick` raises it to 6000 and it vanishes.
const FAKE_ITEM_AGE: i32 = 5999;

/// `GiveCommand.giveItem` 的一件掉落，出手位置和速度已经由 [`toss`] 算好。
///
/// One drop of `GiveCommand.giveItem`, its release position and velocity already worked out
/// by [`toss`].
#[derive(Debug, Clone)]
pub(crate) struct GivenDrop {
    pub(crate) toss: (Vec3, Vec3),
    pub(crate) stack: ItemStack,
    /// 整份放进背包后丢的假物品（`makeFakeItem`：永远捡不起来，下一刻到寿）；否则是放不下的
    /// 那份（`setNoPickUpDelay`、`setTarget(玩家)`：只有这名玩家能马上捡起）。
    ///
    /// The fake item dropped after the whole stack fitted (`makeFakeItem`: never picked up,
    /// gone next tick); otherwise the part that did not fit (`setNoPickUpDelay`,
    /// `setTarget(player)`: only this player can pick it up, at once).
    pub(crate) fake: bool,
}

impl GivenDrop {
    /// 生成到 `region`；`owner` 是被给的玩家的 UUID。
    ///
    /// Spawn into `region`; `owner` is the UUID of the player given the item.
    pub(crate) fn spawn(self, region: &mut Region, owner: [u8; 16]) {
        let fake = self.fake;
        spawn_tossed(region, self.toss, self.stack, |item| {
            if fake {
                item.pickup_delay = NEVER_PICK_UP;
                item.age = FAKE_ITEM_AGE;
            } else {
                item.pickup_delay = 0;
                item.target = Some(owner);
            }
        });
    }
}

/// 主控执行只碰玩家的命令时，别的维度的玩家借在发起人那一份里，他自己的维度不一定借进来：
/// 这时 `/give` 的掉落记在玩家身上（[`Player::pending_given_drops`]），等他回到自己的岛，
/// 在这里按当时算好的位置和速度补生成。
///
/// While the master runs a player-only command, players of other dimensions are lent into
/// the sender's share and their own dimension may not be lent in: `/give` then keeps the
/// drops on the player ([`Player::pending_given_drops`]) and they spawn here, back on the
/// player's own island, with the position and velocity worked out at the time.
fn spawn_pending_given_drops(region: &mut Region) {
    if region
        .players
        .values()
        .all(|player| player.pending_given_drops.is_empty())
    {
        return;
    }
    let pending: Vec<([u8; 16], Vec<GivenDrop>)> = region
        .players
        .values_mut()
        .filter(|player| !player.pending_given_drops.is_empty())
        .map(|player| {
            (
                *player.uuid.as_bytes(),
                std::mem::take(&mut player.pending_given_drops),
            )
        })
        .collect();
    for (owner, drops) in pending {
        for drop in drops {
            drop.spawn(region, owner);
        }
    }
}

/// `Player.aiStep` 按这一刻移动后的位置处理拾取和触碰。
///
/// Player.aiStep handles pickups and touches at the positions after entity movement.
pub(crate) fn pickup_nearby(region: &mut Region) {
    spawn_pending_given_drops(region);
    // `Player.tick` 先减经验拾取冷却，再由玩家触碰实体。
    // Player.tick decrements the experience cooldown before the player touches entities.
    for player in region.players.values_mut() {
        if player.take_xp_delay > 0 {
            player.take_xp_delay -= 1;
        }
    }
    let players: Vec<PlayerId> = region.players.keys().copied().collect();
    for id in players {
        pickup_for(region, id);
    }
}

/// `AbstractCubeMob.playerTouch`：玩家碰到史莱姆，史莱姆能打就打一下，打中了放攻击音效。
/// 官方在 `Player.aiStep` 的 `touch(entity)` 里调，要求玩家活着。
///
/// `AbstractCubeMob.playerTouch`: a slime the player touches hits back when it can and plays
/// its attack sound on a hit. Vanilla calls it from `touch(entity)` in `Player.aiStep`, for
/// living players only.
fn slime_touch(region: &mut Region, id: PlayerId, slime: mc_bamboo_blocks::entity::EntityUid) {
    let alive = region
        .players
        .get(&id)
        .is_some_and(|player| !player.health.is_dead_or_dying());
    if !alive {
        return;
    }
    // 带玩家那一半的世界：受伤当场走正式入口，和生物在自己 tick 里打人是同一条路。
    // A world with the player half: the hit runs the real hurt path at once, the same way
    // a mob hits from its own tick.
    let effects = {
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        mc_bamboo_blocks::entity::mob::slime::player_touch(&mut world, slime, id.0);
        world.drain_effects()
    };
    // 荆棘反打史莱姆时世界里攒下的结果（比如把它打死时给玩家记的击杀）。
    // What the world collected while Thorns hit the slime back (such as the kill credited to
    // the player when it dies).
    if !effects.is_empty() {
        crate::interaction::send_effects(region, None, &effects);
    }
}

/// `SulfurCube.playerTouch`：吞了方块的方块怪被玩家挤开（`playerPush`），挤到了再烫玩家
/// （HOT 原型的 `applyContactDamage`）。
///
/// `SulfurCube.playerTouch`: a cube holding a block is squeezed away by the player
/// (`playerPush`), then burns the player when squeezed (the HOT `applyContactDamage`).
fn sulfur_cube_touch(region: &mut Region, id: PlayerId, cube: mc_bamboo_blocks::entity::EntityUid) {
    let alive = region
        .players
        .get(&id)
        .is_some_and(|player| !player.health.is_dead_or_dying());
    if !alive {
        return;
    }
    let (mut level, ticks) = region.entity_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    mc_bamboo_blocks::entity::mob::sulfur_cube::contact_player_touch(&mut world, cube, id.0);
}

/// `Pufferfish.playerTouch`：玩家碰到膨胀的河豚时受伤、中毒，没被静音时再给这名玩家
/// 发一次 `PUFFER_FISH_STING` 游戏事件（客户端播蜇刺声）。官方在 `Player.aiStep` 的
/// `touch(entity)` 里调，没有近战范围判定。
///
/// `Pufferfish.playerTouch`: hurt and poison a player touching an inflated pufferfish,
/// then send the `PUFFER_FISH_STING` game event to that player unless silenced. Vanilla
/// calls it from `touch(entity)` in `Player.aiStep` with no melee-range check.
fn puffer_touch(
    region: &mut Region,
    id: PlayerId,
    fish: mc_bamboo_blocks::entity::EntityUid,
    silent: bool,
) {
    let alive = region
        .players
        .get(&id)
        .is_some_and(|player| !player.health.is_dead_or_dying());
    if !alive {
        return;
    }
    let seconds = {
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        mc_bamboo_blocks::entity::mob::fish::puffer_player_hit(&mut world, fish, id.0)
    };
    let Some(seconds) = seconds else {
        return;
    };
    // 官方顺序：先发游戏事件，再 `addEffect`。
    // Vanilla order: the game event first, then `addEffect`.
    if !silent {
        let frames = links::encode_frames(&GameEvent {
            event: GameEvent::PUFFER_FISH_STING,
            param: 0.0,
        });
        region.links.send_frames(id, &frames);
    }
    let (mut level, ticks) = region.entity_level();
    let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
    mc_bamboo_blocks::entity::mob::fish::puffer_player_poison(&mut world, id.0, fish, seconds);
}

fn pickup_for(region: &mut Region, id: PlayerId) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    // Player.aiStep 只让活着的非旁观玩家触碰实体。死亡画面期间连接仍在，
    // 但不能捡走地上的物品，也不应抽取经验球或触发拾取回调。
    // The connection survives the death screen; the player must not touch
    // nearby entities or roll an orb until alive again.
    if player.game_mode == GameMode::Spectator || player.health.is_dead_or_dying() {
        return;
    }
    let owner = *player.uuid.as_bytes();
    let creative = player.game_mode == GameMode::Creative;
    let default_reach = player.bounding_box().inflate(1.0, 0.5, 1.0);
    let reach = player
        .riding
        .vehicle
        .and_then(|vehicle| crate::riding::pickup_reach(region, id, vehicle))
        .unwrap_or(default_reach);
    // 官方 `Player.aiStep` 用一次 `Level.getEntities(this, aabb)` 按实体分区
    // 顺序（`SectionPos.asLong` 升序）取候选：经验球和非经验球都在这个顺序里，
    // 最后 `Util.getRandom(orbs, random)` 只挑一颗。`for_each_in_section_order`
    // 复刻这个顺序；`intersects(reach)` 在遍历内部精确过滤。
    //
    // Vanilla `Player.aiStep` collects candidates with one
    // `Level.getEntities(this, aabb)` in entity-section order
    // (`SectionPos.asLong` ascending); both orbs and other entities come from
    // that order, and `Util.getRandom(orbs, random)` picks one orb at the end.
    let mut ids = Vec::new();
    let mut orbs = Vec::new();
    region
        .entities
        .for_each_in_section_order(reach, &mut |public| {
            if matches!(
                public.kind,
                mc_bamboo_blocks::entity::KindPublic::ExperienceOrb { .. }
            ) {
                orbs.push(public.uid);
            } else {
                ids.push(public.uid);
            }
        });
    for entity_id in ids {
        // 先只看公开数据：牧场里一名玩家身边能有几百只普通生物，碰到什么都不做，
        // 不值得为它们各拼一份完整快照。
        // Look at the public data first: a player in a farm stands among
        // hundreds of plain mobs whose touch does nothing, which is not worth
        // assembling a full snapshot of each.
        let Some(public) = region.entities.public_at(entity_id) else {
            continue;
        };
        match &public.kind {
            mc_bamboo_blocks::entity::KindPublic::Mob(mob) => {
                let mob_type = mob.mob_type;
                let silent = mob.silent;
                // 官方 `Player.aiStep` 只碰 `!isRemoved()` 的实体；已经打上移除标记的还留在
                // 这一拍的名单里。
                // Vanilla `Player.aiStep` only touches entities with `!isRemoved()`; a
                // discarded entity still sits in this tick's list.
                if public.removed {
                    continue;
                }
                if mob_type.is_slime_like() {
                    slime_touch(region, id, entity_id);
                } else if mob_type == mc_bamboo_blocks::entity::mob::MobType::SulfurCube {
                    sulfur_cube_touch(region, id, entity_id);
                } else if mob_type == mc_bamboo_blocks::entity::mob::MobType::Pufferfish {
                    puffer_touch(region, id, entity_id, silent);
                }
                continue;
            }
            mc_bamboo_blocks::entity::KindPublic::Arrow(_)
            | mc_bamboo_blocks::entity::KindPublic::Item { .. } => {}
            _ => continue,
        }
        let Some(entity) = region.entities.get(entity_id) else {
            continue;
        };
        if let mc_bamboo_blocks::entity::EntityKind::Arrow(arrow) = &entity.kind {
            if !entity.removed
                && arrow.in_ground
                && arrow.shake_time == 0
                && region
                    .players
                    .get(&id)
                    .is_some_and(|player| !player.health.is_dead_or_dying())
            {
                pickup_arrow(region, id, entity_id, arrow, creative);
            }
            continue;
        }
        if !mc_bamboo_blocks::entity::can_pick_up(&entity, &owner) {
            continue;
        }
        let stack = entity
            .ground()
            .map(|item| item.stack.clone())
            .unwrap_or_else(ItemStack::empty);
        let thrower = entity.ground().and_then(|item| item.thrower);
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::ITEM_PICKUP) != 0
            && crate::plugin::pickup_item(region, id, entity_id, stack.item, stack.count)
        {
            continue;
        }
        let original_stack = stack.clone();
        let original = stack.count;
        let picked_item = stack.item;
        let (left, changed, picked_any) = {
            let Some(player) = region.players.get_mut(&id) else {
                return;
            };
            let before = player.inventory.slots.clone();
            let left = player.inventory.receive(stack, creative);
            let changed = changed_slots(&before, &player.inventory);
            let picked_any = left.count < original || (creative && left.is_empty() && original > 0);
            (left, changed, picked_any)
        };
        if !picked_any {
            continue;
        }
        // `ItemEntity.playerTouch`：`awardStat(Stats.ITEM_PICKED_UP.get(item), orgCount)`，
        // 只捡走一部分时记的也是捡之前整堆的个数。
        //
        // `ItemEntity.playerTouch`: `awardStat(Stats.ITEM_PICKED_UP.get(item), orgCount)`,
        // the whole original count even when only part of the stack fit.
        crate::item_use_stats::award_stat(
            region,
            id,
            Stat::new(StatKind::PickedUp, picked_item),
            original,
        );
        // `ServerPlayer.onItemPickup`：先是 `LivingEntity.onItemPickup`（扔出者是玩家时给他
        // `THROWN_ITEM_PICKED_UP_BY_ENTITY`，实体是捡的人），再在 `getOwner()` 不为空时给捡的人
        // `THROWN_ITEM_PICKED_UP_BY_PLAYER`，实体是扔出者。物品是捡完之后的 `getItem()`：
        // 全捡走时个数改回原来的，只捡走一部分时是剩下的。
        // `ServerPlayer.onItemPickup`: first `LivingEntity.onItemPickup` (a player thrower
        // gets `THROWN_ITEM_PICKED_UP_BY_ENTITY` with the picker as the entity), then, when
        // `getOwner()` is set, the picker gets `THROWN_ITEM_PICKED_UP_BY_PLAYER` with the
        // thrower as the entity. The stack is `getItem()` after the pickup: the original
        // count when all of it went, the rest when only part did.
        if let Some(uuid) = thrower {
            let seen = if left.is_empty() {
                &original_stack
            } else {
                &left
            };
            record_thrown_pickup(region, id, uuid, seen);
        }
        if let Some(player) = region.players.get_mut(&id) {
            for slot in changed {
                inventory::send_slot(player, &mut region.links, slot);
            }
        }
        let empty = left.is_empty();
        entity_tracking::broadcast_take(region, entity_id, id, original);
        region.edit_entity(entity_id, |entity| {
            mc_bamboo_blocks::entity::take_stack(entity, left);
        });
        if empty {
            entity_tracking::remove_tracked(region, entity_id);
        }
    }
    // 官方 `Player.aiStep` 把经验球单独收集起来，最后只碰一颗：
    // `Util.getRandom(list, this.random)` 在名单非空时取一次 `nextInt(size)`。
    // 其它实体（掉落物）是逐个碰的，上面已经按实体分区顺序做完。
    //
    // Official `Player.aiStep` collects orbs separately and touches exactly one
    // at the end: `Util.getRandom(list, this.random)` draws one `nextInt(size)`
    // when the list is non-empty. Other entities were touched above in section
    // order.
    if !orbs.is_empty() {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        let chosen = orbs[player.random.next_int_bounded(orbs.len() as i32) as usize];
        crate::experience_pickup::pickup_orb(region, id, chosen);
    }
}

fn pickup_arrow(
    region: &mut Region,
    id: PlayerId,
    uid: i32,
    arrow: &mc_bamboo_blocks::entity::arrow::Arrow,
    creative: bool,
) {
    use mc_bamboo_blocks::entity::arrow::{ArrowVariant, Pickup};
    // `ThrownTrident.playerTouch`：有主人的三叉戟只有主人能碰；没有主人时谁都能碰。
    // `ThrownTrident.playerTouch`: only the owner can touch an owned trident;
    // a trident with no owner can be touched by anyone.
    if arrow.variant == ArrowVariant::Trident {
        let owned = region.players.get(&id).is_some_and(|player| {
            arrow
                .owner_uuid
                .is_none_or(|uuid| uuid == *player.uuid.as_bytes())
        });
        if !owned {
            return;
        }
    }
    match arrow.pickup {
        Pickup::Disallowed => return,
        Pickup::CreativeOnly if !creative => return,
        Pickup::CreativeOnly => {}
        Pickup::Allowed => {
            if region.hook_mask & (1 << mc_bamboo_plugin::abi::ITEM_PICKUP) != 0
                && crate::plugin::pickup_item(
                    region,
                    id,
                    uid,
                    arrow.pickup_item.item,
                    arrow.pickup_item.count,
                )
            {
                return;
            }
            let Some(player) = region.players.get_mut(&id) else {
                return;
            };
            let before = player.inventory.slots.clone();
            let (_, added) = player
                .inventory
                .receive_with_add_result(arrow.pickup_item.clone(), creative);
            for slot in changed_slots(&before, &player.inventory) {
                inventory::send_slot(player, &mut region.links, slot);
            }
            if !added {
                return;
            }
        }
    }
    entity_tracking::broadcast_take(region, uid, id, 1);
    region.edit_entity(uid, |entity| entity.removed = true);
    entity_tracking::remove_tracked(region, uid);
}

fn changed_slots(before: &[ItemStack], inventory: &Inventory) -> Vec<usize> {
    before
        .iter()
        .zip(inventory.slots.iter())
        .enumerate()
        .filter(|(_, (previous, current))| previous != current)
        .map(|(index, _)| index)
        .collect()
}

fn throw_position(player: &Player) -> Vec3 {
    let feet = player.position();
    // `getEyeY() - 0.3F`。眼高和 0.3 都由 float 提升。
    // `getEyeY() - 0.3F`. Eye height and 0.3 are both widened from float.
    Vec3::new(
        feet.x,
        feet.y + f64::from(player.eye_height() as f32) - f64::from(0.3_f32),
        feet.z,
    )
}

fn throw_delta(player: &mut Player) -> Vec3 {
    let degrees = (std::f64::consts::PI / 180.0) as f32;
    let sin_x = mth::sin(f64::from(player.pitch * degrees));
    let cos_x = mth::cos(f64::from(player.pitch * degrees));
    let sin_y = mth::sin(f64::from(player.yaw * degrees));
    let cos_y = mth::cos(f64::from(player.yaw * degrees));
    let full_turn = (std::f64::consts::PI * 2.0) as f32;
    let direction = player.random.next_float() * full_turn;
    let spread = 0.02 * player.random.next_float();
    let y_jitter = (player.random.next_float() - player.random.next_float()) * 0.1;
    // 散开方向是 `Math.cos` / `Math.sin`（不是查表的 `Mth`），用 `jmath` 对齐 JVM，
    // 不用平台 libm。
    // The spread direction uses `Math.cos` / `Math.sin` (not the `Mth` tables); `jmath`
    // matches the JVM where the platform libm may not.
    Vec3::new(
        f64::from(-sin_y * cos_x * 0.3) + jmath::cos(f64::from(direction)) * f64::from(spread),
        f64::from(-sin_x * 0.3 + 0.1 + y_jitter),
        f64::from(cos_y * cos_x * 0.3) + jmath::sin(f64::from(direction)) * f64::from(spread),
    )
}

/// 玩家随机源的种子，和实体一样由 ID 决定，测试才能重放。
///
/// The player's random seed is derived from the id, same as entities, so tests can replay it.
pub(crate) fn player_random(id: PlayerId) -> JavaRandom {
    JavaRandom::new(i64::from(id.0) ^ ENTITY_RANDOM_SEED)
}

/// 用真实玩家拾取流程重放一支箭；满背包时可预留一叠箭的空位。
///
/// Replay one arrow through the real pickup phase, optionally with a full inventory
/// and an existing arrow stack of the specified size.
#[cfg(any(test, feature = "oracle-samples"))]
pub fn replay_arrow_pickup(
    count: i32,
    pickup: mc_bamboo_blocks::entity::arrow::Pickup,
    grounded: bool,
    shake: u8,
    creative: bool,
    full_inventory: Option<i32>,
) -> (bool, i32, i32) {
    use mc_bamboo_blocks::entity::EntityKind;
    use mc_bamboo_data::items;
    let id = PlayerId(100);
    let at = Vec3::new(0.5, 64.0, 0.5);
    let mut region = Region::new(2, 20, false);
    let mut player = Player::new(
        id,
        uuid::Uuid::nil(),
        "ArrowTest".to_owned(),
        if creative {
            GameMode::Creative
        } else {
            GameMode::Survival
        },
        mc_bamboo_protocol::packet::play::ClientInformation::default(),
        at,
    );
    if let Some(arrows) = full_inventory {
        player.inventory.slots[9..45].fill(ItemStack::new(items::STONE, 64));
        if arrows > 0 {
            player.inventory.slots[inventory::HOTBAR_START] = ItemStack::new(items::ARROW, arrows);
        }
    }
    region.insert_player(player);
    let mut entity = Entity::arrow(at);
    let EntityKind::Arrow(arrow) = &mut entity.kind else {
        unreachable!()
    };
    arrow.pickup = pickup;
    arrow.in_ground = grounded;
    arrow.shake_time = shake;
    arrow.pickup_item = ItemStack::new(items::ARROW, count);
    let uid = region.entities.spawn(entity);
    // 捡完的箭当场离表，从离场日志里读它离场时的样子（官方读的是已移除的那支箭）。
    // A picked-up arrow leaves the table at once; read it back from the departure
    // log as it was when it left (vanilla reads the removed arrow).
    region.entities.log_departures(true);
    pickup_nearby(&mut region);
    let mut departed = region.entities.log_departures(false);
    let entity = region
        .entities
        .get(uid)
        .or_else(|| departed.pop().filter(|entity| entity.id == uid))
        .unwrap();
    let EntityKind::Arrow(arrow) = &entity.kind else {
        unreachable!()
    };
    let arrows = region.players[&id]
        .inventory
        .slots
        .iter()
        .filter(|stack| stack.item == items::ARROW)
        .map(|stack| stack.count)
        .sum();
    (entity.removed, arrows, arrow.pickup_item.count)
}

fn record_thrown_pickup(region: &mut Region, picker: PlayerId, uuid: [u8; 16], stack: &ItemStack) {
    use crate::advancement_triggers::{
        entity_descriptor, item_stack_json, player_descriptor, record,
    };
    let player = region
        .players
        .iter()
        .find_map(|(id, p)| (*p.uuid.as_bytes() == uuid).then_some(*id));
    let owner = if let Some(thrower) = player {
        record(
            region,
            thrower,
            "minecraft:thrown_item_picked_up_by_entity",
            serde_json::json!({"item": item_stack_json(stack), "entity": player_descriptor(region, picker)}),
        );
        player_descriptor(region, thrower)
    } else {
        let Some(uid) = region.entities.uid_by_uuid(&uuid) else {
            return;
        };
        entity_descriptor(region, uid)
    };
    record(
        region,
        picker,
        "minecraft:thrown_item_picked_up_by_player",
        serde_json::json!({"item": item_stack_json(stack), "entity": owner}),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_blocks::entity::{Entity, EntityKind, arrow::Pickup};
    use mc_bamboo_protocol::packet::play::ClientInformation;
    use uuid::Uuid;

    #[test]
    fn partial_arrow_pickup_leaves_the_original_arrow_in_survival() {
        assert_eq!(
            replay_arrow_pickup(2, Pickup::Allowed, true, 0, false, Some(63)),
            (false, 64, 2),
        );
        assert_eq!(
            replay_arrow_pickup(2, Pickup::Allowed, true, 0, true, Some(63)),
            (true, 64, 2),
        );
    }

    #[test]
    fn a_player_pushes_a_loaded_sulfur_cube_on_touch() {
        use mc_bamboo_blocks::entity::mob::{MobType, sulfur_cube};
        let id = PlayerId(104);
        let mut region = Region::new(2, 20, false);
        let at = Vec3::new(0.5, 64.0, 0.5);
        let mut player = Player::new(
            id,
            Uuid::nil(),
            "Pusher".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            at,
        );
        player.motion.mark_loaded();
        player.motion.known_movement = Vec3::new(0.5, 0.0, 0.0);
        region.insert_player(player);
        let mut cube = Entity::by_mob_type(MobType::SulfurCube, Vec3::new(1.0, 64.0, 0.5));
        cube.with_mob(|me, mob| {
            sulfur_cube::equip_item(
                me,
                mob,
                &mc_bamboo_protocol::item::ItemStack::new(mc_bamboo_data::items::DIRT, 1),
            )
        })
        .unwrap()
        .unwrap();
        let uid = region.entities.spawn(cube);
        pickup_nearby(&mut region);
        let entity = region.entities.get(uid).unwrap();
        assert_eq!(entity.delta.x, 2.0 * f64::from(0.3_f32));
        let mob = entity.kind.mob().unwrap();
        assert_eq!(mob.sulfur_cube.push_sound_cooldown, 10);
    }

    /// 膨胀到最高一档的河豚：玩家碰到它时掉血并中毒 120 刻。测试区域的难度是简单，
    /// `MobAttack` 按难度缩放：3 点变成 `3 / 2 + 1 = 2.5`。
    ///
    /// A pufferfish at the top puff state: a touching player loses health and gets 120
    /// ticks of poison. The test region is on easy difficulty, so `MobAttack` scales:
    /// 3 becomes `3 / 2 + 1 = 2.5`.
    #[test]
    fn a_puffed_pufferfish_hurts_and_poisons_a_touching_player() {
        let id = PlayerId(101);
        let mut region = Region::new(2, 20, false);
        let at = Vec3::new(0.5, 64.0, 0.5);
        region.insert_player(Player::new(
            id,
            Uuid::nil(),
            "PufferTest".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            at,
        ));
        // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
        // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
        region.players.get_mut(&id).unwrap().motion.mark_loaded();
        let mut fish = Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::Pufferfish,
            Vec3::new(0.9, 64.0, 0.5),
        );
        fish.set_uuid([7; 16]);
        fish.with_mob(|_, mob| {
            mob.fish.puff_state = 2;
        })
        .expect("a pufferfish is a mob");
        region.entities.spawn(fish);
        pickup_nearby(&mut region);
        let player = &region.players[&id];
        assert_eq!(player.health.health, 17.5);
        assert!(
            player
                .effects
                .has(mc_bamboo_data::registries::mob_effect::POISON)
        );
    }

    #[test]
    fn a_deflated_pufferfish_does_not_hurt_a_touching_player() {
        let id = PlayerId(102);
        let mut region = Region::new(2, 20, false);
        let at = Vec3::new(0.5, 64.0, 0.5);
        region.insert_player(Player::new(
            id,
            Uuid::nil(),
            "PufferTest".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            at,
        ));
        // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
        // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
        region.players.get_mut(&id).unwrap().motion.mark_loaded();
        let fish = Entity::by_mob_type(
            mc_bamboo_blocks::entity::mob::MobType::Pufferfish,
            Vec3::new(0.9, 64.0, 0.5),
        );
        region.entities.spawn(fish);
        pickup_nearby(&mut region);
        let player = &region.players[&id];
        assert_eq!(player.health.health, 20.0);
        assert!(
            !player
                .effects
                .has(mc_bamboo_data::registries::mob_effect::POISON)
        );
    }

    fn thrower_of(region: &Region) -> Vec<Option<[u8; 16]>> {
        region
            .entities
            .iter()
            .filter_map(|entity| entity.ground().map(|item| item.thrower))
            .collect()
    }

    /// `createItemStackToDrop(.., thrownFromHand)`：亲手扔的记下扔出者，背包放不下掉出来的
    /// 不记；捡起时扔出者拿 `thrown_item_picked_up_by_entity`（实体是捡的人），捡的人拿
    /// `thrown_item_picked_up_by_player`（实体是扔出者）。没有扔出者时两样都没有。
    ///
    /// `createItemStackToDrop(.., thrownFromHand)`: a hand throw records the thrower, a stack
    /// that no longer fits does not; on pickup the thrower gets
    /// `thrown_item_picked_up_by_entity` (the picker as the entity) and the picker gets
    /// `thrown_item_picked_up_by_player` (the thrower as the entity). Neither fires
    /// without a thrower.
    #[test]
    fn a_thrown_stack_remembers_its_thrower_for_pickup_triggers() {
        let thrower = PlayerId(101);
        let picker = PlayerId(102);
        let mut region = Region::new(2, 20, false);
        for (id, uuid, at) in [
            (thrower, [1; 16], Vec3::new(0.5, 64.0, 0.5)),
            (picker, [2; 16], Vec3::new(8.5, 64.0, 0.5)),
        ] {
            region.insert_player(Player::new(
                id,
                Uuid::from_bytes(uuid),
                format!("Thrower{}", id.0),
                GameMode::Survival,
                ClientInformation::default(),
                at,
            ));
        }
        throw_from_hand(&mut region, thrower, ItemStack::new(1, 3));
        assert_eq!(thrower_of(&region), vec![Some([1; 16])]);
        spawn_throw(&mut region, thrower, ItemStack::new(1, 2));
        let mut throwers = thrower_of(&region);
        throwers.sort();
        assert_eq!(throwers, vec![None, Some([1; 16])]);
        for uid in region.entities.ids() {
            region.entities.with_mut_dyn(uid, &mut |entity| {
                entity.position = Vec3::new(8.5, 64.0, 0.5);
                if let EntityKind::Item(item) = &mut entity.kind {
                    item.pickup_delay = 0;
                }
            });
        }
        region.pending_triggers.clear();
        pickup_nearby(&mut region);
        let fired: Vec<(i32, &str, serde_json::Value)> = region
            .pending_triggers
            .iter()
            .filter(|event| event.trigger.starts_with("minecraft:thrown_item"))
            .map(|event| {
                (
                    event.player.0,
                    event.trigger,
                    event.payload["entity"]["type"].clone(),
                )
            })
            .collect();
        assert_eq!(
            fired,
            vec![
                (
                    101,
                    "minecraft:thrown_item_picked_up_by_entity",
                    serde_json::json!("minecraft:player")
                ),
                (
                    102,
                    "minecraft:thrown_item_picked_up_by_player",
                    serde_json::json!("minecraft:player")
                ),
            ]
        );
    }

    #[test]
    fn embedded_arrow_pickup_checks_mode_and_shake() {
        let id = PlayerId(100);
        let mut region = Region::new(2, 20, false);
        let at = Vec3::new(0.5, 64.0, 0.5);
        region.insert_player(Player::new(
            id,
            Uuid::nil(),
            "ArrowTest".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            at,
        ));
        let embed = |pickup, shake_time, region: &mut Region| {
            let mut entity = Entity::arrow(at);
            let EntityKind::Arrow(arrow) = &mut entity.kind else {
                unreachable!()
            };
            arrow.pickup = pickup;
            arrow.in_ground = true;
            arrow.shake_time = shake_time;
            region.entities.spawn(entity)
        };
        let refused = embed(Pickup::Disallowed, 0, &mut region);
        let shaky = embed(Pickup::Allowed, 1, &mut region);
        let creative = embed(Pickup::CreativeOnly, 0, &mut region);
        let ready = embed(Pickup::Allowed, 0, &mut region);

        pickup_nearby(&mut region);
        for stays in [refused, shaky, creative] {
            assert!(!region.entities.get(stays).unwrap().removed);
        }
        assert!(region.entities.get(ready).is_none(), "捡起的箭当场离表");
        assert_eq!(
            region.players[&id]
                .inventory
                .slots
                .iter()
                .filter(|stack| stack.item == mc_bamboo_data::items::ARROW)
                .map(|stack| stack.count)
                .sum::<i32>(),
            1
        );

        region.players.get_mut(&id).unwrap().game_mode = GameMode::Creative;
        pickup_nearby(&mut region);
        assert!(region.entities.get(creative).is_none(), "捡起的箭当场离表");
        assert_eq!(
            region.players[&id]
                .inventory
                .slots
                .iter()
                .filter(|stack| stack.item == mc_bamboo_data::items::ARROW)
                .map(|stack| stack.count)
                .sum::<i32>(),
            1
        );
    }
}
