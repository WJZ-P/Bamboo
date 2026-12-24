//! 吃东西 / 喝东西：`Consumable.startConsuming` → `LivingEntity.updateUsingItem`
//! → `ItemStack.finishUsingItem` → `Consumable.onConsume`。
//!
//! 组件从物品的 [`defaults::resolve`] 读（补丁优先），不手写物品常量表。
//! 状态只存相对倒计时 `use_item_remaining`，拆岛 / 并岛不需要时钟平移。
//!
//! Eating and drinking, following vanilla's `Consumable` component path.
//! Only a relative countdown is stored.

use mc_bamboo_data::registries::data_component_type as kinds;
use mc_bamboo_protocol::{
    components::{
        ComponentPatch, ComponentValue,
        cursor::Holder,
        defaults,
        value::{ConsumeEffect, SoundEvent},
    },
    item::ItemStack,
};

use crate::{inbound::PlayerId, player::Player, region::Region};

/// 玩家正在使用一件可消耗物品。`remaining` 是剩余刻数（相对倒计时）。
///
/// One item being consumed; `remaining` is a relative countdown.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct UsingItem {
    pub hand: mc_bamboo_core::Hand,
    pub item: i32,
    pub remaining: i32,
    pub total: i32,
    /// `BundleItem.onUseTick` 的倒出状态；其它物品是 `false`。
    pub bundle: bool,
    /// 有 `consumable` 组件的物品怎么嚼、怎么喝；望远镜、号角这些是 `None`。
    ///
    /// How an item with a `consumable` component is chewed or drunk; `None` for spyglasses,
    /// horns and the like.
    pub bites: Option<Bites>,
}

/// `Consumable.emitParticlesAndSounds` 要的那部分组件。
///
/// What `Consumable.emitParticlesAndSounds` reads from the component.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bites {
    pub sound: Holder<SoundEvent>,
    /// 动画是 `DRINK`：音量和音高的算法和吃不一样。
    ///
    /// The animation is `DRINK`, which picks its volume and pitch differently.
    pub drink: bool,
    pub particles: bool,
}

/// 一次使用能不能开始：`Consumable.canConsume` 的满饥饿判定，
/// 以及 `canAlwaysEat` / 创造模式。
///
/// `Consumable.canConsume`: full hunger, `canAlwaysEat`, creative mode.
pub(crate) fn can_start(player: &Player, stack: &ItemStack) -> Option<(i32, i32, Bites)> {
    if stack.is_empty() {
        return None;
    }
    let patch = ComponentPatch::from_opaque(stack).ok()?;
    let kind = mc_bamboo_data::registries::data_component_type::CONSUMABLE;
    let ComponentValue::Consumable {
        consume_seconds,
        animation,
        sound,
        has_consume_particles,
        ..
    } = defaults::resolve(stack.item, &patch, kind)?
    else {
        return None;
    };
    let total = (consume_seconds * 20.0) as i32;
    if let Some(ComponentValue::Food { can_always_eat, .. }) = defaults::resolve(
        stack.item,
        &patch,
        mc_bamboo_data::registries::data_component_type::FOOD,
    ) && !*can_always_eat
        && player.health.food.food_level >= 20
        && player.game_mode != mc_bamboo_protocol::packet::play::GameMode::Creative
    {
        return None;
    }
    let bites = Bites {
        sound: sound.clone(),
        drink: *animation == ITEM_USE_ANIMATION_DRINK,
        particles: *has_consume_particles,
    };
    Some((stack.item, total, bites))
}

/// `Consumable.startConsuming`：时长 > 0 时进「正在使用」状态；
/// 否则当场结算（0 刻的可消耗物品）。返回是否开始 / 已结算。
///
/// `Consumable.startConsuming`; zero-tick items settle at once.
pub(crate) fn start(region: &mut Region, id: PlayerId, hand: mc_bamboo_core::Hand) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    let stack = player.inventory.held(hand).clone();
    let Some((item, total, bites)) = can_start(player, &stack) else {
        return false;
    };
    if total <= 0 {
        // 没进过使用状态，`stopUsingItem` 不发事件，栈还在不在都一样。
        // The using state was never entered, so `stopUsingItem` emits nothing either way.
        let _ = complete(region, id, hand, item);
        return true;
    }
    if player.use_item.is_some() || player.weapon_use.is_some() {
        return true;
    }
    player.use_item = Some(UsingItem {
        hand,
        item,
        remaining: total,
        total,
        bundle: false,
        bites: Some(bites),
    });
    // `LivingEntity` 的使用标志在实体元数据里，观察者要看得见。
    player.sync.metadata_dirty = true;
    // `startUsingItem` 末尾的 `causeUseVibration(ITEM_INTERACT_START)`。
    announce_start(region, id, hand, &stack);
    true
}

/// `LivingEntity.startUsingItem` 在发出使用振动前先同步装备。
/// Send the hand before the use vibration in `LivingEntity.startUsingItem`.
pub(crate) fn announce_start(
    region: &mut Region,
    id: PlayerId,
    hand: mc_bamboo_core::Hand,
    stack: &ItemStack,
) {
    crate::entity_sync::send_using_hand(region, id, hand, stack);
    use_vibration(
        region,
        id,
        stack,
        mc_bamboo_blocks::game_event::GameEvent::ItemInteractStart,
    );
}

/// `ItemStack.causeUseVibration`：开始用（`startUsingItem`）发 `ITEM_INTERACT_START`，停下
/// （`stopUsingItem`）发 `ITEM_INTERACT_FINISH`，都从玩家的精确坐标。
///
/// `ItemStack.causeUseVibration`: `ITEM_INTERACT_START` on `startUsingItem` and
/// `ITEM_INTERACT_FINISH` on `stopUsingItem`, both at the player's exact position.
pub(crate) fn use_vibration(
    region: &mut Region,
    id: PlayerId,
    stack: &ItemStack,
    event: mc_bamboo_blocks::game_event::GameEvent,
) {
    crate::player_fishing::cause_use_vibration(region, id, stack, event);
}

/// `LivingEntity.stopUsingItem`：停下正在用的物品（消耗品 / 刷子 / 收纳袋 / 武器 / 盾牌），
/// 清掉标志并在确实处于使用状态时发 `ITEM_INTERACT_FINISH`。
///
/// `LivingEntity.stopUsingItem`: stop any active item use (consumable, brush, bundle,
/// weapon or shield), mark metadata dirty and emit `ITEM_INTERACT_FINISH` if active.
pub(crate) fn stop_using_item(region: &mut Region, id: PlayerId) {
    let used = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        if let Some(using) = take_used(
            &region.extended_hooks,
            &mut region.plugins,
            region.global.time.0,
            player,
        ) {
            player.sync.metadata_dirty = true;
            let held = player.inventory.held(using.hand);
            if held.item == using.item {
                Some(held.clone())
            } else {
                Some(ItemStack::new(using.item, 1))
            }
        } else if let Some(using) = player.weapon_use.take() {
            if region
                .extended_hooks
                .contains(mc_bamboo_plugin::abi::PLAYER_STOP_USING_ITEM)
            {
                crate::plugin::stopped_using(
                    &mut region.plugins,
                    region.global.time.0,
                    player,
                    using.hand,
                    using.item,
                    using.time_held(),
                );
            }
            player.sync.metadata_dirty = true;
            let held = player.inventory.held(using.hand);
            if held.item == using.item {
                Some(held.clone())
            } else {
                Some(ItemStack::new(using.item, 1))
            }
        } else {
            None
        }
    };
    if let Some(stack) = used {
        use_vibration(
            region,
            id,
            &stack,
            mc_bamboo_blocks::game_event::GameEvent::ItemInteractFinish,
        );
    }
}

/// `BundleItem.use`：只登记「正在使用」状态，返回 `SUCCESS`。
pub(crate) fn start_bundle(player: &mut Player, hand: mc_bamboo_core::Hand, item: i32) -> bool {
    if player.use_item.is_some() || player.weapon_use.is_some() {
        return true;
    }
    let total = crate::menu::bundle::USE_DURATION;
    player.use_item = Some(UsingItem {
        hand,
        item,
        remaining: total,
        total,
        bundle: true,
        bites: None,
    });
    player.sync.metadata_dirty = true;
    true
}

/// 刷子的使用从当前视线命中开始，和右键包给出的坐标无关。
pub(crate) fn start_brush(
    region: &mut Region,
    id: PlayerId,
    hand: mc_bamboo_core::Hand,
    actor: &mc_bamboo_blocks::context::Actor,
) {
    let boots = region
        .players
        .get(&id)
        .is_some_and(|player| wearing_leather_boots(player));
    let (mut level, ticks) = region.block_level();
    let world = mc_bamboo_blocks::World::new(&mut level, ticks);
    if mc_bamboo_blocks::brush::hit(&world, actor, boots).is_none() {
        return;
    }
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    if player.use_item.is_none() && player.weapon_use.is_none() {
        let total = mc_bamboo_blocks::brush::USE_DURATION;
        player.use_item = Some(UsingItem {
            hand,
            item: mc_bamboo_data::items::BRUSH,
            remaining: total,
            total,
            bundle: false,
            bites: None,
        });
        player.sync.metadata_dirty = true;
        let stack = player.inventory.held(hand).clone();
        announce_start(region, id, hand, &stack);
    }
}

fn wearing_leather_boots(player: &Player) -> bool {
    player
        .inventory
        .equipment(mc_bamboo_protocol::packet::play::EquipmentSlot::Feet)
        .is_some_and(|stack| stack.item == mc_bamboo_data::items::LEATHER_BOOTS)
}

fn brush_tick(region: &mut Region, id: PlayerId, hand: mc_bamboo_core::Hand, remaining: i32) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let actor = crate::interaction::actor_of(player, id);
    let tool = player.inventory.held(hand);
    if actor.item_in(hand) != mc_bamboo_data::items::BRUSH || remaining <= 0 {
        release(region, id);
        return;
    }
    let tool = tool.clone();
    let boots = wearing_leather_boots(player);
    let (mut level, ticks) = region.block_level();
    let world = mc_bamboo_blocks::World::new(&mut level, ticks);
    let Some(hit) = mc_bamboo_blocks::brush::hit(&world, &actor, boots) else {
        release(region, id);
        return;
    };
    if mc_bamboo_blocks::brush::is_stroke(remaining) {
        let (effects, unpacked) = crate::durability::run(region, id, hand, |region| {
            let (mut level, ticks) = region.block_level();
            let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
            let unpacked = mc_bamboo_blocks::brush::stroke(&mut world, hit, &actor, hand, &tool);
            (world.into_effects(), unpacked)
        });
        // `BrushableBlockEntity.unpackLootTable`：解包时给刷的玩家触发 `GENERATE_LOOT`。
        // `BrushableBlockEntity.unpackLootTable` fires `GENERATE_LOOT` for the brushing player.
        if let Some(table) = unpacked {
            crate::container_loot::record_generated(region, id, table);
        }
        crate::interaction::send_effects(region, Some(id), &effects);
    }
    if let Some(player) = region.players.get_mut(&id)
        && let Some(using) = player.use_item.as_mut()
    {
        using.remaining -= 1;
        if using.remaining == 0 {
            // 刷满 200 刻：`completeUsingItem` 先给本人发事件 9，刷子没有 `consumable`，
            // `finishUsingItem` 原样返回，再 `stopUsingItem`。
            // A full 200-tick brush: `completeUsingItem` sends event 9; the brush has no
            // `consumable`, so `finishUsingItem` returns it as is before `stopUsingItem`.
            send_use_item_complete(region, id);
            release(region, id);
        }
    }
}

/// `BundleItem.onUseTick` 加 `dropContent`：本刻倒出一件时记统计、播倒出音效。
fn bundle_tick(
    region: &mut Region,
    id: PlayerId,
    hand: mc_bamboo_core::Hand,
    item: i32,
    remaining: i32,
) {
    if !crate::menu::bundle::should_drop(remaining) {
        return;
    }
    let position = {
        let Some(player) = region.players.get(&id) else {
            return;
        };
        if player.inventory.held(hand).item != item {
            return;
        }
        player.position()
    };
    let taken = {
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        let slot = player.inventory.hand_slot(hand);
        let stack = &mut player.inventory.slots[slot];
        if region.hook_mask & (1 << mc_bamboo_plugin::abi::ITEM_DROP) != 0 {
            let mut bundle = stack.clone();
            let taken = crate::menu::bundle::drop_one(&mut bundle);
            if taken.as_ref().is_some_and(|s| {
                crate::plugin::drop_stack(
                    &mut region.plugins,
                    region.global.time.0,
                    player,
                    s.item,
                    s.count,
                )
            }) {
                return;
            }
            player.inventory.slots[slot] = bundle;
            taken
        } else {
            crate::menu::bundle::drop_one(stack)
        }
    };
    let Some(taken) = taken else {
        return;
    };
    // 官方 `dropContent` 每倒出一件按这个顺序发两个音效：`playRemoveOneSound`
    // （`Player.playSound`，玩家精确坐标）→ `Player.drop` → `playDropContentsSound`
    // （`blockPosition()+0.5`）。两次音高各取一次 `level.random.nextFloat()`，
    // 两个 `Level.playSound` 的 `seed` 各取一次 `soundSeedGenerator.nextLong()`。
    //
    // Vanilla `dropContent` emits two sounds per item in this order:
    // `playRemoveOneSound` (`Player.playSound`, exact player position) →
    // `Player.drop` → `playDropContentsSound` (`blockPosition()+0.5`). Each pitch
    // draws one `level.random.nextFloat()`, and each `Level.playSound` seed draws
    // one `soundSeedGenerator.nextLong()`.
    let remove_roll = region.random.source().next_float();
    let remove_seed = region.sound_seed_generator.source().next_long();
    let remove_one = mc_bamboo_protocol::packet::play::Sound {
        sound: crate::menu::bundle::Sound::RemoveOne.id(),
        inline: None,
        source: mc_bamboo_data::sounds::PLAYERS,
        x: position.x,
        y: position.y,
        z: position.z,
        volume: 0.8,
        pitch: crate::menu::bundle::pitch(crate::menu::bundle::Sound::RemoveOne, remove_roll),
        seed: remove_seed,
    };
    crate::interaction::send_sound(region, Some(id), &remove_one);
    // `Player.drop(stack, true, PREDICTED)`：位置、速度和拾取延迟走正式丢出路径。
    // Use the regular throw path for position, velocity and pickup delay.
    crate::drops::throw_from_hand(region, id, taken);
    let block = mc_bamboo_core::BlockPos::containing(position);
    let drop_roll = region.random.source().next_float();
    let drop_seed = region.sound_seed_generator.source().next_long();
    let drop_contents = mc_bamboo_protocol::packet::play::Sound {
        sound: crate::menu::bundle::Sound::DropContents.id(),
        inline: None,
        source: mc_bamboo_data::sounds::PLAYERS,
        x: f64::from(block.x) + 0.5,
        y: f64::from(block.y) + 0.5,
        z: f64::from(block.z) + 0.5,
        volume: 0.8,
        pitch: crate::menu::bundle::pitch(crate::menu::bundle::Sound::DropContents, drop_roll),
        seed: drop_seed,
    };
    crate::interaction::send_sound(region, None, &drop_contents);
    crate::item_use_stats::award(region, id, item);
    if let Some(player) = region.players.get_mut(&id) {
        let slot = player.inventory.hand_slot(hand);
        crate::inventory::send_slot(player, &mut region.links, slot);
    }
}

/// `ServerPlayer.completeUsingItem` 发给本人的实体事件：用完了。
///
/// The entity event `ServerPlayer.completeUsingItem` sends to the user: use complete.
const USE_ITEM_COMPLETE: u8 = 9;

/// `ServerPlayer.completeUsingItem` 的第一步：`useItem` 非空且正在用时先给本人发实体事件 9，
/// 再走 `LivingEntity.completeUsingItem`（`finishUsingItem`、`stopUsingItem`）。吃喝、山羊角、
/// 刷子和收纳袋用满时都从这里发。瞬间吃完的（`consume_seconds` 为 0）不走这里。
///
/// The first step of `ServerPlayer.completeUsingItem`: with a non-empty `useItem` in use,
/// send entity event 9 to the user before `LivingEntity.completeUsingItem`
/// (`finishUsingItem`, `stopUsingItem`). Eating, drinking, goat horns, brushes and bundles
/// that run out all send it here; instant consumption does not complete a use.
pub(crate) fn send_use_item_complete(region: &mut Region, id: PlayerId) {
    region.links.send(
        id,
        &mc_bamboo_protocol::packet::play::EntityEvent {
            entity_id: id.0,
            event: USE_ITEM_COMPLETE,
        },
    );
}

/// `Consumable.emitParticlesAndSounds`：嚼 / 喝一口。吃的音量、吃的音高、喝的音高和 `count` 个
/// 粒子依次取玩家随机源，随后紫颂果才取坐标。粒子由客户端自己放；声音是 `Player.playSound`，
/// 也就是 `level.playSound(this, …)`：本人的客户端自己放，只发给别人。
///
/// `Consumable.emitParticlesAndSounds`: one bite or sip. The eating volume, the eating pitch, the
/// drinking pitch and `count` particles draw from the player's random in that order, before
/// chorus fruit picks a spot. Clients spawn the particles themselves; the sound is
/// `Player.playSound`, that is `level.playSound(this, …)`: the player's own client plays it, so it
/// only goes to others.
fn bite(region: &mut Region, id: PlayerId, bites: &Bites, count: usize) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let random = &mut player.random;
    let eat_volume = if random.next_boolean() { 0.5 } else { 1.0 };
    let eat_pitch = triangle(random, 1.0, 0.2);
    let drink_pitch = between(random, 0.9, 1.0);
    if bites.particles {
        for _ in 0..4 * count {
            random.next_float();
        }
    }
    let (volume, pitch) = if bites.drink {
        (0.5, drink_pitch)
    } else {
        (eat_volume, eat_pitch)
    };
    play_at_player(
        region,
        id,
        Some(id),
        &bites.sound,
        mc_bamboo_data::sounds::PLAYERS,
        volume,
        pitch,
    );
}

/// `RandomSource.triangle(float, float)`。
fn triangle(random: &mut mc_bamboo_blocks::entity::JavaRandom, mode: f32, deviation: f32) -> f32 {
    let first = random.next_float();
    mode + deviation * (first - random.next_float())
}

/// `Mth.randomBetween`。
fn between(random: &mut mc_bamboo_blocks::entity::JavaRandom, min: f32, max: f32) -> f32 {
    random.next_float() * (max - min) + min
}

/// `level.playSound(except, x, y, z, sound, source, volume, pitch)`，在玩家的精确坐标上；种子取
/// 一次 `soundSeedGenerator`，内联音效带着自己的固定范围。
///
/// `level.playSound(except, x, y, z, sound, source, volume, pitch)` at the player's exact
/// position; the seed is one `soundSeedGenerator` draw and inline sounds carry their fixed range.
fn play_at_player(
    region: &mut Region,
    id: PlayerId,
    except: Option<PlayerId>,
    sound: &Holder<SoundEvent>,
    source: mc_bamboo_data::sounds::SoundSource,
    volume: f32,
    pitch: f32,
) {
    let Some(at) = region.players.get(&id).map(|player| player.position()) else {
        return;
    };
    let (sound, inline, range) = wire_sound(sound);
    let packet = mc_bamboo_protocol::packet::play::Sound {
        sound,
        inline,
        source,
        x: at.x,
        y: at.y,
        z: at.z,
        volume,
        pitch,
        seed: region.sound_seed_generator.source().next_long(),
    };
    crate::interaction::send_sound_in_range(region, except, &packet, range);
}

/// `Sound` 包里的注册表 ID、内联名字和固定范围。
///
/// The registry id, inline name and fixed range for a `Sound` packet.
fn wire_sound(sound: &Holder<SoundEvent>) -> (i32, Option<String>, Option<f32>) {
    match sound {
        Holder::Id(sound) => (*sound, None, None),
        Holder::Inline(event) => (0, Some(event.location.clone()), event.fixed_range),
    }
}

/// `LivingEntity.updateUsingItem`：每刻 --，到 0 时 `completeUsingItem()`。
///
/// `LivingEntity.updateUsingItem`: tick down and complete at zero.
pub(crate) fn tick(region: &mut Region) {
    let ids: Vec<PlayerId> = region.players.keys().copied().collect();
    for id in ids {
        let Some(player) = region.players.get_mut(&id) else {
            continue;
        };
        // keepInventory 保留手中物品，不保留正在进行的吃喝或武器蓄力。
        // Cancel before completion or the weapon tick, even if the stack is unchanged.
        if player.dead {
            if player.use_item.is_some() || player.weapon_use.is_some() {
                stop_using_item(region, id);
            }
            continue;
        }
        let Some(using) = player.use_item.as_mut() else {
            continue;
        };
        let (check_hand, check_item) = (using.hand, using.item);
        if player.inventory.held(check_hand).item != check_item {
            // `LivingEntity.updatingUsingItem`：手里的物品已经换掉或丢掉，停用并发
            // `ITEM_INTERACT_FINISH`。
            // `LivingEntity.updatingUsingItem`: the held item changed or was dropped;
            // stop using and emit `ITEM_INTERACT_FINISH`.
            take_used(
                &region.extended_hooks,
                &mut region.plugins,
                region.global.time.0,
                player,
            );
            player.sync.metadata_dirty = true;
            use_vibration(
                region,
                id,
                &ItemStack::new(check_item, 1),
                mc_bamboo_blocks::game_event::GameEvent::ItemInteractFinish,
            );
            continue;
        }
        // `ServerPlayer.updateUsingItem`：每刻先 `USING_ITEM.trigger(player, 正在用的物品)`。
        // 没有判据在听时不拼事件。
        // `ServerPlayer.updateUsingItem` first fires `USING_ITEM.trigger(player, item in use)`
        // every tick; nothing is built when no criterion listens.
        if crate::advancement_triggers::listens(player, "minecraft:using_item") {
            let payload = serde_json::json!({
                "item": crate::advancement_triggers::item_stack_json(
                    player.inventory.held(check_hand),
                ),
            });
            crate::advancement_triggers::record(region, id, "minecraft:using_item", payload);
        }
        let Some(player) = region.players.get_mut(&id) else {
            continue;
        };
        let Some(using) = player.use_item.as_mut() else {
            continue;
        };
        if using.item == mc_bamboo_data::items::BRUSH && !using.bundle {
            let (hand, remaining) = (using.hand, using.remaining);
            brush_tick(region, id, hand, remaining);
            continue;
        }
        if using.bundle {
            let (hand, item, remaining) = (using.hand, using.item, using.remaining);
            player.use_item = None;
            player.sync.metadata_dirty = true;
            bundle_tick(region, id, hand, item, remaining);
            if let Some(player) = region.players.get_mut(&id)
                && player.inventory.held(hand).item == item
                && remaining > 1
            {
                player.use_item = Some(UsingItem {
                    hand,
                    item,
                    remaining: remaining - 1,
                    total: crate::menu::bundle::USE_DURATION,
                    bundle: true,
                    bites: None,
                });
                player.sync.metadata_dirty = true;
            } else {
                // 用满了（手里还是这只收纳袋）：`completeUsingItem` 先给本人发事件 9，
                // `finishUsingItem` 原样返回。换了手里的东西就只停用。之后都是
                // `stopUsingItem` 的 `ITEM_INTERACT_FINISH`。
                // Ran out with the bundle still in hand: `completeUsingItem` sends event 9
                // first and `finishUsingItem` returns the stack. A swapped item only stops.
                // Either way `stopUsingItem` then emits `ITEM_INTERACT_FINISH`.
                if region
                    .extended_hooks
                    .contains(mc_bamboo_plugin::abi::PLAYER_STOP_USING_ITEM)
                    && let Some(player) = region.players.get(&id)
                {
                    crate::plugin::stopped_using(
                        &mut region.plugins,
                        region.global.time.0,
                        player,
                        hand,
                        item,
                        crate::menu::bundle::USE_DURATION
                            .saturating_sub(remaining.saturating_sub(1)),
                    );
                }
                if remaining <= 1
                    && region
                        .players
                        .get(&id)
                        .is_some_and(|player| player.inventory.held(hand).item == item)
                {
                    send_use_item_complete(region, id);
                }
                let used = held_or(region, id, hand, item);
                use_vibration(
                    region,
                    id,
                    &used,
                    mc_bamboo_blocks::game_event::GameEvent::ItemInteractFinish,
                );
            }
            continue;
        }
        if crate::player_horn::is_horn(using.item) {
            // `updateUsingItem`：`--useItemRemaining == 0` 才收尾，时长不是正数的永远吹不完。
            // `completeUsingItem` 对山羊角不吃不扣：给本人发实体事件 9，再 `stopUsingItem`。
            //
            // `updateUsingItem` completes only when the decrement hits zero, so a
            // non-positive duration never finishes. Completing a horn consumes nothing:
            // entity event 9 to the user, then `stopUsingItem`.
            using.remaining = using.remaining.saturating_sub(1);
            if using.remaining != 0 {
                continue;
            }
            let hand = using.hand;
            take_used(
                &region.extended_hooks,
                &mut region.plugins,
                region.global.time.0,
                player,
            );
            player.sync.metadata_dirty = true;
            let used = player.inventory.held(hand).clone();
            send_use_item_complete(region, id);
            use_vibration(
                region,
                id,
                &used,
                mc_bamboo_blocks::game_event::GameEvent::ItemInteractFinish,
            );
            continue;
        }
        if using.item == mc_bamboo_data::items::SPYGLASS {
            // `updateUsingItem`：`--useItemRemaining == 0` 时 `completeUsingItem`。望远镜的
            // `finishUsingItem` 只放收起的声音，栈原样，接着 `stopUsingItem`。
            //
            // `updateUsingItem` completes when the decrement hits zero. A spyglass's
            // `finishUsingItem` only plays the stop sound and keeps the stack, then
            // `stopUsingItem` runs.
            using.remaining = using.remaining.saturating_sub(1);
            if using.remaining != 0 {
                continue;
            }
            let hand = using.hand;
            take_used(
                &region.extended_hooks,
                &mut region.plugins,
                region.global.time.0,
                player,
            );
            player.sync.metadata_dirty = true;
            let used = player.inventory.held(hand).clone();
            send_use_item_complete(region, id);
            crate::player_spyglass::stop_sound(region, id);
            use_vibration(
                region,
                id,
                &used,
                mc_bamboo_blocks::game_event::GameEvent::ItemInteractFinish,
            );
            continue;
        }
        if using.total <= 0 {
            // `getUseDuration` 是 0（末影之眼）：`--useItemRemaining` 到不了 0，不结算，
            // 等松手或换手。
            // A zero `getUseDuration` (eye of ender): `--useItemRemaining` never reaches 0,
            // so nothing completes until release or a hand change.
            continue;
        }
        if using.remaining % 4 == 0
            && using.total - using.remaining > (using.total as f32 * 0.21875) as i32
        {
            let bites = using.bites.clone();
            if let Some(bites) = bites {
                bite(region, id, &bites, 5);
            }
        }
        let Some(player) = region.players.get_mut(&id) else {
            continue;
        };
        let Some(using) = player.use_item.as_mut() else {
            continue;
        };
        if using.remaining > 0 {
            using.remaining -= 1;
        }
        if using.remaining > 0 {
            continue;
        }
        let (hand, item) = (using.hand, using.item);
        take_used(
            &region.extended_hooks,
            &mut region.plugins,
            region.global.time.0,
            player,
        );
        player.sync.metadata_dirty = true;
        let used = player.inventory.held(hand).clone();
        let origin = player.position();
        let previous_teleport = player.teleport.latest_id;
        send_use_item_complete(region, id);
        // `completeUsingItem`：`finishUsingItem` 之后 `stopUsingItem` 对官方的 `useItem` 那一个
        // 栈对象 `causeUseVibration(ITEM_INTERACT_FINISH)`。吃掉的是最后一个时它已经被
        // `consume(1)` 扣空，空栈读不到 `use_effects`，不发；手里换成的剩余物是另一个栈。
        //
        // `completeUsingItem`: after `finishUsingItem`, `stopUsingItem` calls
        // `causeUseVibration(ITEM_INTERACT_FINISH)` on the official `useItem` stack object.
        // When the last one was eaten `consume(1)` emptied it, an empty stack has no
        // `use_effects` and nothing is emitted; the remainder now in hand is another stack.
        if complete(region, id, hand, item) {
            use_vibration(
                region,
                id,
                &used,
                mc_bamboo_blocks::game_event::GameEvent::ItemInteractFinish,
            );
        }
        // tickPlayer 在 doTick 后还原本刻起点，传送确认再落到目标位置。
        // tickPlayer restores the initial position after doTick. The acknowledgement commits the target.
        if let Some(player) = region.players.get_mut(&id)
            && player.teleport.latest_id != previous_teleport
            && player.teleport.is_awaiting()
        {
            player.set_position(&mut region.player_grid, origin);
        }
    }
}

/// 手里还是这件物品就用手里那一堆，否则按物品 ID 造一个（缺省组件）。
fn held_or(region: &Region, id: PlayerId, hand: mc_bamboo_core::Hand, item: i32) -> ItemStack {
    region
        .players
        .get(&id)
        .map(|player| player.inventory.held(hand))
        .filter(|stack| stack.item == item)
        .cloned()
        .unwrap_or_else(|| ItemStack::new(item, 1))
}

/// `Player.releaseUsingItem` / `Player.stopUsingItem`：中断不结算。
pub(crate) fn release(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id)
        && let Some(using) = take_used(
            &region.extended_hooks,
            &mut region.plugins,
            region.global.time.0,
            player,
        )
    {
        player.sync.metadata_dirty = true;
        // `releaseUsingItem`：手里还是用着的那件才 `releaseUsing`；望远镜的是放收起的声音。
        // `releaseUsingItem` calls `releaseUsing` only while the used item is still in hand;
        // a spyglass plays its stop sound there.
        if using.item == mc_bamboo_data::items::SPYGLASS
            && player.inventory.held(using.hand).item == using.item
        {
            crate::player_spyglass::stop_sound(region, id);
        }
        // `stopUsingItem`：正在用才发 `ITEM_INTERACT_FINISH`。
        let used = held_or(region, id, using.hand, using.item);
        use_vibration(
            region,
            id,
            &used,
            mc_bamboo_blocks::game_event::GameEvent::ItemInteractFinish,
        );
    }
}

/// `ItemUseAnimation.DRINK` 的序号。
///
/// The ordinal of `ItemUseAnimation.DRINK`.
const ITEM_USE_ANIMATION_DRINK: i32 = 2;

/// `ItemStack.finishUsingItem` → `Consumable.onConsume`：
/// 先 `FoodData.eat`，再按组件顺序应用 `on_consume_effects`，
/// 然后 `use_remainder` 替换手里的物品、减 1 个。
///
/// 返回用的那一堆还在不在：`consume(1)` 把它扣空了（生存模式吃掉最后一个）就是假，
/// `stopUsingItem` 靠它决定发不发 `ITEM_INTERACT_FINISH`。
///
/// `ItemStack.finishUsingItem` → `Consumable.onConsume`. Returns whether the used stack is
/// still there: false once `consume(1)` emptied it (the last one eaten in survival), which
/// is what `stopUsingItem` goes by for `ITEM_INTERACT_FINISH`.
pub(crate) fn complete(
    region: &mut Region,
    id: PlayerId,
    hand: mc_bamboo_core::Hand,
    item: i32,
) -> bool {
    let Some(player) = region.players.get(&id) else {
        return true;
    };
    let stack = player.inventory.held(hand).clone();
    if stack.is_empty() || stack.item != item {
        return true;
    }
    let Ok(patch) = ComponentPatch::from_opaque(&stack) else {
        return true;
    };
    if region.hook_mask & (1 << mc_bamboo_plugin::abi::ITEM_CONSUME) != 0
        && crate::plugin::item_consume(
            &mut region.plugins,
            region.global.time.0,
            player,
            hand,
            &stack,
        )
    {
        crate::inventory::sync_after_consume(region, id);
        return false;
    }
    let mut during_tick = false;
    let mut bite_sound = None;
    if let Some(ComponentValue::Consumable {
        consume_seconds,
        animation,
        sound,
        has_consume_particles,
        ..
    }) = defaults::resolve(item, &patch, kinds::CONSUMABLE)
    {
        let bites = Bites {
            sound: sound.clone(),
            drink: *animation == ITEM_USE_ANIMATION_DRINK,
            particles: *has_consume_particles,
        };
        bite(region, id, &bites, 16);
        during_tick = *consume_seconds * 20.0 >= 1.0;
        bite_sound = Some(bites.sound);
    }
    // `FoodData.eat(nutrition, saturation)`。
    if let Some(ComponentValue::Food {
        nutrition,
        saturation,
        ..
    }) = defaults::resolve(item, &patch, kinds::FOOD)
    {
        // `FoodProperties.onConsume`：进食声、`FoodData.eat`、打嗝。两声都是
        // `level.playSound(null, …)`，客户端不放，本人也要发。
        // `FoodProperties.onConsume`: the eating sound, `FoodData.eat` and the burp. Both are
        // `level.playSound(null, …)`, which clients skip, so the eater gets them too.
        if let Some(sound) = &bite_sound
            && let Some(player) = region.players.get_mut(&id)
        {
            let pitch = triangle(&mut player.random, 1.0, 0.4);
            play_at_player(
                region,
                id,
                None,
                sound,
                mc_bamboo_data::sounds::NEUTRAL,
                1.0,
                pitch,
            );
        }
        crate::player_effects::eat_food(region, id, *nutrition, *saturation);
        if bite_sound.is_some()
            && let Some(player) = region.players.get_mut(&id)
        {
            let pitch = between(&mut player.random, 0.9, 1.0);
            let burp = mc_bamboo_data::sounds::sound_event("minecraft:entity.player.burp");
            play_at_player(
                region,
                id,
                None,
                &Holder::Id(i32::from(burp)),
                mc_bamboo_data::sounds::PLAYERS,
                0.5,
                pitch,
            );
        }
    }
    // 物品的 `potion_contents` / `suspicious_stew_effects`。
    apply_item_effects(region, id, &stack, &patch);
    // 官方 `OminousBottleAmplifier`（`ConsumableListener.onConsume`）：喝不祥之瓶给
    // 120000 刻 BAD_OMEN，等级取组件值，ambient=false、visible=false、showIcon=true。
    //
    // Vanilla `OminousBottleAmplifier.onConsume`: 120000-tick BAD_OMEN at the
    // component amplifier, ambient=false, visible=false, showIcon=true.
    if let Some(ComponentValue::OminousBottleAmplifier(amplifier)) =
        defaults::resolve(item, &patch, kinds::OMINOUS_BOTTLE_AMPLIFIER)
    {
        use mc_bamboo_blocks::entity::mob::effects::EffectInstance;
        let mut effect = EffectInstance::with_flags(
            mc_bamboo_data::registries::mob_effect::BAD_OMEN,
            120000,
            *amplifier,
            false,
            false,
        );
        // 官方六参数构造把 showIcon 单独设为 true，与 visible 分开。
        // The six-argument constructor sets showIcon=true independently of visible.
        effect.show_icon = true;
        crate::player_effects::give(region, id, effect);
    }
    // `Consumable.onConsume` 的 `on_consume_effects`。
    if let Some(ComponentValue::Consumable {
        on_consume_effects,
        animation,
        ..
    }) = defaults::resolve(item, &patch, kinds::CONSUMABLE)
    {
        let drink = *animation == ITEM_USE_ANIMATION_DRINK;
        for effect in on_consume_effects.clone() {
            apply_consume_effect(region, id, &effect);
        }
        // 效果之后、`consume(1)` 之前 `user.gameEvent(DRINK 动画 ? DRINK : EAT)`。
        // After the effects and before `consume(1)`: `user.gameEvent(DRINK if the animation is
        // DRINK, else EAT)`.
        crate::player_fishing::player_game_event(
            region,
            id,
            if drink {
                mc_bamboo_blocks::game_event::GameEvent::Drink
            } else {
                mc_bamboo_blocks::game_event::GameEvent::Eat
            },
        );
    }
    // `ItemStack.consume(1, player)`：创造模式（`hasInfiniteMaterials`）不扣。然后
    // `UseRemainder.convertIntoRemainder`：创造模式不给剩余物；扣空了手里换成剩余物；没扣空就
    // `handleExtraItemsCreatedOnUse`（进背包，放不下的 `drop(stack, false)`）。
    //
    // `ItemStack.consume(1, player)` leaves a creative (`hasInfiniteMaterials`) stack alone.
    // Then `UseRemainder.convertIntoRemainder`: nothing in creative; the remainder replaces an
    // emptied stack; otherwise `handleExtraItemsCreatedOnUse` adds it to the inventory and
    // drops what does not fit with `drop(stack, false)`.
    let remainder = match defaults::resolve(item, &patch, kinds::USE_REMAINDER) {
        Some(ComponentValue::UseRemainder(template)) => {
            let (added, removed) = template.components.to_opaque();
            Some(ItemStack {
                item: template.item,
                count: template.count.max(1),
                bundle_selected: None,
                added,
                removed,
            })
        }
        _ => None,
    };
    let mut survives = true;
    let mut overflow = None;
    if let Some(player) = region.players.get_mut(&id)
        && player.game_mode != mc_bamboo_protocol::packet::play::GameMode::Creative
    {
        let slot = player.inventory.hand_slot(hand);
        let held = &mut player.inventory.slots[slot];
        held.count -= 1;
        if held.count <= 0 {
            survives = false;
            *held = remainder.unwrap_or_else(ItemStack::empty);
        } else if let Some(extra) = remainder {
            let left = player.inventory.receive(extra, false);
            if !left.is_empty() {
                overflow = Some(left);
            }
        }
    }
    // 冷却读扣减前的物品；此处本刻的冷却时钟已经走过，开始包仍带完整时长。
    // Read the pre-consumption stack. The cooldown clock already ran, but send the full duration.
    if let Some(ComponentValue::UseCooldown {
        seconds,
        cooldown_group,
    }) = defaults::resolve(item, &patch, kinds::USE_COOLDOWN)
        && let Some(player) = region.players.get_mut(&id)
    {
        let duration = (*seconds * 20.0) as i32;
        let remaining = duration.saturating_sub(i32::from(during_tick));
        let group = cooldown_group
            .clone()
            .unwrap_or_else(|| crate::item_cooldowns::CooldownKey::Item(item).group_name());
        let mut packet = mc_bamboo_protocol::packet::play::Cooldown { group, duration };
        region.links.send(id, &packet);
        if remaining > 0 {
            player
                .cooldowns
                .add(item, cooldown_group.as_deref(), remaining);
        } else {
            packet.duration = 0;
            region.links.send(id, &packet);
        }
    }
    if let Some(left) = overflow {
        crate::drops::spawn_throw(region, id, left);
    }
    crate::inventory::sync_after_consume(region, id);
    // 官方 `ConsumeItemTrigger.trigger(ServerPlayer, ItemStack)`。
    let name = mc_bamboo_data::items::ITEMS
        .get(item as usize)
        .map(|item| item.name)
        .unwrap_or("minecraft:air");
    crate::advancement_triggers::record(
        region,
        id,
        "minecraft:consume_item",
        serde_json::json!({"item": name}),
    );
    survives
}

fn apply_consume_effect(region: &mut Region, id: PlayerId, effect: &ConsumeEffect) {
    match effect {
        ConsumeEffect::ApplyEffects {
            effects,
            probability,
        } => {
            // `ApplyStatusEffectsConsumeEffect.apply`：不管概率多少都先从玩家随机源取一次
            // `nextFloat()`，`>= probability` 才不挂（概率 1 时也取这一次数）。
            // `ApplyStatusEffectsConsumeEffect.apply` always draws one `nextFloat()` from
            // the player random first, even at probability 1, and skips on `>= probability`.
            let roll = region
                .players
                .get_mut(&id)
                .map(|player| player.random.next_float())
                .unwrap_or(0.0);
            if roll >= *probability {
                return;
            }
            for instance in effects {
                let mut effect = mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_flags(
                    instance.effect,
                    instance.details.duration,
                    instance.details.amplifier,
                    instance.details.ambient,
                    instance.details.show_particles,
                );
                // `ApplyEffects` 组件的 `show_icon` 是独立字段，不走官方五参数构造的缺省。
                effect.show_icon = instance.details.show_icon;
                crate::player_effects::give(region, id, effect);
            }
        }
        // `ClearAllStatusEffectsConsumeEffect` → `LivingEntity.removeAllEffects()`：
        // 有益效果也一起清（牛奶、不死图腾）。
        // `ClearAllStatusEffectsConsumeEffect` → `LivingEntity.removeAllEffects()`,
        // beneficial effects included (milk, the totem).
        ConsumeEffect::ClearAllEffects => {
            crate::player_effects::clear(region, id, None);
        }
        // `RemoveStatusEffectsConsumeEffect`：集合里每个效果各 `removeEffect` 一次（蜂蜜瓶解毒）。
        // `RemoveStatusEffectsConsumeEffect`: `removeEffect` for each effect in the set (the
        // honey bottle cures poison).
        ConsumeEffect::RemoveEffects { effects } => {
            for effect in crate::player_effects::holder_set_effects(effects) {
                crate::player_effects::clear(region, id, Some(effect));
            }
        }
        // `PlaySoundConsumeEffect`：`level.playSound(null, blockPosition(), sound,
        // getSoundSource(), 1, 1)`，方块中心、玩家类别、喝的人自己也听得到（不祥之瓶的破瓶声）。
        // `PlaySoundConsumeEffect`: `level.playSound(null, blockPosition(), sound,
        // getSoundSource(), 1, 1)` at the block centre in the players category, the drinker
        // included (the ominous bottle's dispose sound).
        ConsumeEffect::PlaySound { sound } => {
            play_consume_sound(
                &region.players,
                &mut region.links,
                &region.sound_seed_generator,
                id,
                sound,
            );
        }
        ConsumeEffect::TeleportRandomly {
            diameter,
            directional_particles,
        } => {
            teleport_randomly(region, id, *diameter, *directional_particles);
        }
    }
}

/// `PlaySoundConsumeEffect.apply` 落到玩家身上：`level.playSound(null, blockPosition(), sound,
/// PLAYERS, 1, 1)`，玩家所在方块中心，种子取 `soundSeedGenerator`，本人也收；内联音效带着
/// 自己的固定范围。吃喝和不死图腾共用。
///
/// `PlaySoundConsumeEffect.apply` on a player: `level.playSound(null, blockPosition(), sound,
/// PLAYERS, 1, 1)` at the centre of the player's block, seeded from `soundSeedGenerator`,
/// heard by the player too; inline sounds carry their fixed range. Shared by eating and the
/// totem.
pub(crate) fn play_consume_sound(
    players: &crate::player::PlayerMap,
    links: &mut crate::links::Links,
    sound_seeds: &mc_bamboo_blocks::LevelRandom,
    id: PlayerId,
    sound: &Holder<SoundEvent>,
) {
    let Some(player) = players.get(&id) else {
        return;
    };
    let block = mc_bamboo_core::BlockPos::containing(player.position());
    let (sound, inline, range) = wire_sound(sound);
    let packet = mc_bamboo_protocol::packet::play::Sound {
        sound,
        inline,
        source: mc_bamboo_data::sounds::PLAYERS,
        x: f64::from(block.x) + 0.5,
        y: f64::from(block.y) + 0.5,
        z: f64::from(block.z) + 0.5,
        volume: 1.0,
        pitch: 1.0,
        seed: sound_seeds.source().next_long(),
    };
    crate::interaction::send_ranged_sound(players, links, None, &packet, range);
}

/// `TeleportRandomlyConsumeEffect.apply` 落到玩家身上（吃紫颂果）：最多 16 次，每次从玩家随机源
/// 取三个 `nextDouble` 定目标；骑着东西就先下来；落点判定和狐狸共用
/// [`mc_bamboo_blocks::entity::mob::random_teleport`]。成功后照官方顺序：`ServerPlayer.teleportTo`
/// （保留速度和朝向的相对传送）、46 号实体事件（自己和跟踪者）、在原位置发 `TELEPORT` 游戏事件、
/// 在新位置放 `item.chorus_fruit.teleport`（PLAYERS，不排除自己）、按需发 2017 等级事件，最后清
/// 摔落距离。
///
/// `TeleportRandomlyConsumeEffect.apply` on a player (eating chorus fruit): up to 16 tries,
/// each drawing three `nextDouble`s from the player random; a riding player dismounts first;
/// the landing check is shared with foxes in
/// [`mc_bamboo_blocks::entity::mob::random_teleport`]. On success, in vanilla order:
/// `ServerPlayer.teleportTo` (a relative teleport keeping velocity and rotation), entity event
/// 46 (self and trackers), the `TELEPORT` game event at the old position,
/// `item.chorus_fruit.teleport` at the new one (PLAYERS, the eater included), level event 2017
/// when asked, then the fall distance reset.
pub(crate) fn teleport_randomly(
    region: &mut Region,
    id: PlayerId,
    diameter: f32,
    directional: bool,
) {
    use mc_bamboo_blocks::{
        Effect, World,
        entity::mob::random_teleport,
        game_event::{GameEvent, dispatch::EventContext},
        shape::Aabb,
    };

    // `noCollision(null, box)` 的实体部分：`canBeCollidedWith(null)` 的船、活着的潜影贝和
    // 静止计时里的快乐恶魂。
    // The entity part of `noCollision(null, box)`: boats, living shulkers and happy ghasts on
    // their still timeout, all `canBeCollidedWith(null)`.
    let colliders: Vec<Aabb> = if region.entities.has_hard_colliders() {
        region
            .entities
            .hard_colliding_uids()
            .filter_map(|uid| region.entities.public_at(uid))
            .filter(|public| mc_bamboo_blocks::entity::store::can_be_collided_with(public, false))
            .map(|public| public.bounding_box())
            .collect()
    } else {
        Vec::new()
    };
    for _ in 0..random_teleport::CONSUME_ATTEMPTS {
        let (min_y, logical_height) = {
            let (mut level, ticks) = region.block_level();
            let world = World::new(&mut level, ticks);
            (world.min_y(), world.dimension().logical_height)
        };
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        let position = player.position();
        let random = &mut player.random;
        let wanted = random_teleport::consume_attempt(
            position,
            diameter,
            min_y,
            logical_height,
            &mut || random.next_double(),
        );
        if player.riding.vehicle.is_some() {
            crate::riding::stop_riding(region, id);
        }
        let Some(player) = region.players.get(&id) else {
            return;
        };
        let old = player.position();
        let bounds = player.bounding_box();
        let (half, height) = (
            (bounds.max_x - bounds.min_x) / 2.0,
            bounds.max_y - bounds.min_y,
        );
        let landing = {
            let (mut level, ticks) = region.block_level();
            let world = World::new(&mut level, ticks);
            let bounds_at = |at: mc_bamboo_core::Vec3| {
                Aabb::new(
                    at.x - half,
                    at.y,
                    at.z - half,
                    at.x + half,
                    at.y + height,
                    at.z + half,
                )
            };
            let entity_collision = |bounds: Aabb| {
                let area = bounds.inflated(1.0e-7);
                colliders.iter().any(|other| other.intersects(area))
            };
            random_teleport::random_teleport_target(
                &world,
                wanted,
                &bounds_at,
                &entity_collision,
                random_teleport::consumable_does_not_teleport_to,
            )
        };
        let Some(landing) = landing else {
            continue;
        };
        if crate::plugin::refuses_teleport(
            region,
            id,
            region.dim,
            landing,
            mc_bamboo_plugin::abi::TELEPORT_BY_CHORUS_FRUIT,
        ) {
            return;
        }
        let now = region.tick;
        let Some(player) = region.players.get_mut(&id) else {
            return;
        };
        crate::movement::teleport_keeping_motion(
            player,
            &mut region.links,
            &mut region.player_grid,
            now,
            landing,
        );
        player.motion.fall_distance = 0.0;
        let effects = {
            let (mut level, ticks) = region.block_level();
            let mut world = World::new(&mut level, ticks);
            world.push_effect(Effect::EntityEvent {
                entity: id.0,
                event: 46,
            });
            world.game_event(
                GameEvent::Teleport,
                old,
                EventContext {
                    source_entity: Some(id.0),
                    ..Default::default()
                },
            );
            world.play_sound(
                landing,
                mc_bamboo_data::sounds::sound_event("minecraft:item.chorus_fruit.teleport"),
                mc_bamboo_data::sounds::PLAYERS,
                1.0,
                1.0,
                false,
            );
            if directional {
                let from = mc_bamboo_core::BlockPos::containing(old);
                let to = mc_bamboo_core::BlockPos::containing(landing);
                world.level_event(
                    2017,
                    from,
                    random_teleport::clamped_pack_difference(from, to),
                );
            }
            world.drain_effects()
        };
        crate::interaction::send_effects(region, Some(id), &effects);
        return;
    }
}

/// `PotionContents.onConsume` 和 `SuspiciousStewEffects.onConsume`。
///
/// 药水先是自带的效果，再是自定义效果，时长都乘 `potion_duration_scale`；瞬间效果当场
/// `applyInstantaneousEffect(user, user, user, 等级, 1.0)`。炖菜一律 `addEffect`，饱和也不例外：
/// 持续几刻就补几次。
///
/// A potion applies its own effects, then the custom ones, all scaled by `potion_duration_scale`;
/// instantaneous ones run `applyInstantaneousEffect(user, user, user, amplifier, 1.0)` at once. A
/// stew always uses `addEffect`, saturation included, which feeds once per tick it lasts.
fn apply_item_effects(
    region: &mut Region,
    id: PlayerId,
    stack: &ItemStack,
    patch: &ComponentPatch,
) {
    use mc_bamboo_blocks::entity::mob::effects::{EffectInstance, is_instantaneous};
    for effect in mc_bamboo_blocks::entity::arrow::potion_effect_instances(stack) {
        if effect.effect == mc_bamboo_data::registries::mob_effect::INSTANT_DAMAGE {
            drink_harming(region, id, effect.amplifier);
        } else if is_instantaneous(effect.effect) {
            crate::player_effects::apply_instantaneous(region, id, effect.effect, effect.amplifier);
        } else {
            crate::player_effects::give(region, id, effect);
        }
    }
    if let Some(ComponentValue::SuspiciousStewEffects(effects)) =
        defaults::resolve(stack.item, patch, kinds::SUSPICIOUS_STEW_EFFECTS)
    {
        for effect in effects {
            crate::player_effects::give(
                region,
                id,
                EffectInstance::new(effect.effect, effect.duration),
            );
        }
    }
}

/// `HealOrHarmMobEffect.applyInstantaneousEffect`：喝下去的伤害药水，来源是
/// `indirectMagic(user, user)`。
///
/// `HealOrHarmMobEffect.applyInstantaneousEffect` for a harming potion that was drunk: the source
/// is `indirectMagic(user, user)`.
fn drink_harming(region: &mut Region, id: PlayerId, amplifier: i32) {
    use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let source = DamageSource {
        attacker: Some(id.0),
        direct: Some(id.0),
        attacker_is_player: true,
        creative_player: player.game_mode == mc_bamboo_protocol::packet::play::GameMode::Creative,
        position: Some(player.position()),
        attacker_uuid: Some(*player.uuid.as_bytes()),
        ..DamageSource::environment(DamageKind::IndirectMagic)
    };
    let amount = 6_i32.wrapping_shl(amplifier as u32) as f32;
    crate::player_hurt::hurt_player(region, id, source, amount, &mut None);
}

fn take_used(
    hooks: &mc_bamboo_plugin::ExtendedHooks,
    plugins: &mut Option<Box<crate::plugin::IslandPlugins>>,
    now: i64,
    player: &mut Player,
) -> Option<UsingItem> {
    let using = player.use_item.take()?;
    if hooks.contains(mc_bamboo_plugin::abi::PLAYER_STOP_USING_ITEM) {
        crate::plugin::stopped_using(
            plugins,
            now,
            player,
            using.hand,
            using.item,
            using.total.saturating_sub(using.remaining),
        );
    }
    Some(using)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_core::{Hand, Vec3};
    use mc_bamboo_data::{
        items,
        registries::{data_component_type as kinds, mob_effect},
    };
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode, PlayerActionKind};
    use uuid::Uuid;

    fn region_with_item(item: i32, count: i32) -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::default(),
        );
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot] = ItemStack::new(item, count);
        region.insert_player(player);
        (region, id)
    }

    #[test]
    fn the_official_default_components_drive_consumption() {
        let (region, id) = region_with_item(items::BREAD, 1);
        let bread = region.players[&id].inventory.held(Hand::Main).clone();
        let patch = ComponentPatch::from_opaque(&bread).unwrap();
        // 面包有 `food` 和 `consumable`，时长 32 刻。
        assert!(defaults::resolve(bread.item, &patch, kinds::FOOD).is_some());
        // 满饥饿时 `canAlwaysEat=false` 的面包不能开始；饥饿 19 时可以。
        assert_eq!(can_start(&region.players[&id], &bread), None);
        let (mut hungry, hungry_id) = region_with_item(items::BREAD, 1);
        hungry
            .players
            .get_mut(&hungry_id)
            .unwrap()
            .health
            .food
            .food_level = 19;
        assert!(can_start(&hungry.players[&hungry_id], &bread).is_some());
    }

    #[test]
    fn eating_advances_the_countdown_and_applies_food_and_remainder() {
        let (mut region, id) = region_with_item(items::SUSPICIOUS_STEW, 1);
        region.players.get_mut(&id).unwrap().health.food.food_level = 10;
        assert!(start(&mut region, id, Hand::Main));
        let using = region.players[&id].use_item.clone().unwrap();
        assert_eq!(using.total, 32);
        for _ in 0..31 {
            tick(&mut region);
        }
        assert!(region.players[&id].use_item.is_some());
        assert_eq!(region.players[&id].health.food.food_level, 10);
        tick(&mut region);
        assert!(region.players[&id].use_item.is_none());
        // 谜之炖菜吃 6 点、留一个碗。
        assert_eq!(region.players[&id].health.food.food_level, 16);
        assert_eq!(
            region.players[&id].inventory.held(Hand::Main).item,
            items::BOWL
        );
    }

    /// 牛奶的 `ClearAllStatusEffectsConsumeEffect` 是 `removeAllEffects()`：有益的也清。
    ///
    /// Milk's `ClearAllStatusEffectsConsumeEffect` is `removeAllEffects()`: beneficial
    /// effects go too.
    #[test]
    fn milk_clears_every_effect_and_leaves_a_bucket() {
        let (mut region, id) = region_with_item(items::MILK_BUCKET, 1);
        crate::player_effects::give(
            &mut region,
            id,
            mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_amplifier(
                mob_effect::POISON,
                600,
                0,
            ),
        );
        crate::player_effects::give(
            &mut region,
            id,
            mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_amplifier(
                mob_effect::SPEED,
                600,
                0,
            ),
        );
        assert!(start(&mut region, id, Hand::Main));
        for _ in 0..32 {
            tick(&mut region);
        }
        assert!(!region.players[&id].effects.has(mob_effect::POISON));
        assert!(!region.players[&id].effects.has(mob_effect::SPEED));
        assert_eq!(
            region.players[&id].inventory.held(Hand::Main).item,
            items::BUCKET
        );
    }

    /// 紫颂果：吃完从玩家随机源取点，落到 16 格方框里铺着石头的地面上，摔落距离清零；
    /// 没有地面可落时 16 次都失败，人留在原地（取数照样发生）。
    ///
    /// Chorus fruit: after eating, the target comes from the player random and lands on the
    /// stone floor inside the 16-block box with the fall distance cleared; with nowhere to
    /// land all 16 tries fail and the player stays (the draws still happen).
    #[test]
    fn chorus_fruit_teleports_onto_the_floor() {
        let (mut region, id) = region_with_item(items::CHORUS_FRUIT, 1);
        region.use_infinite_flat_chunks();
        for x in -10..=10 {
            for z in -10..=10 {
                region.chunks.set_block(
                    mc_bamboo_core::BlockPos::new(x, 63, z),
                    mc_bamboo_data::blocks::STONE,
                );
            }
        }
        let start_at = Vec3::new(0.5, 72.0, 0.5);
        {
            let Region {
                players,
                player_grid,
                ..
            } = &mut region;
            let player = players.get_mut(&id).unwrap();
            player.set_position(player_grid, start_at);
            player.motion.fall_distance = 3.0;
            player.random = mc_bamboo_blocks::entity::JavaRandom::new(42);
        }
        assert!(start(&mut region, id, Hand::Main));
        for _ in 0..32 {
            tick(&mut region);
        }
        let player = &region.players[&id];
        assert_eq!(player.position(), start_at);
        assert!(player.teleport.is_awaiting());
        let landed = player.teleport.awaiting_position.unwrap();
        // 剩余 24、20、16、12、8、4 刻各 5 个粒子，完成时 16 个，另有食物的三次音高取数。
        // Five particles at 24, 20, 16, 12, 8 and 4, then 16 at completion and three food pitch draws.
        let facts = mc_bamboo_data::dimension::DimensionFacts::of(region.dim);
        let mut expected = mc_bamboo_blocks::entity::JavaRandom::new(42);
        for _ in 0..(6 * (4 + 5 * 4) + 4 + 16 * 4 + 3) {
            expected.next_float();
        }
        let mut swapped = expected;
        let wanted = mc_bamboo_blocks::entity::mob::random_teleport::consume_attempt(
            start_at,
            16.0,
            facts.min_y,
            facts.logical_height,
            &mut || expected.next_double(),
        );
        let scanned = mc_bamboo_core::BlockPos::containing(wanted).y - 64;
        assert!(scanned >= 0, "{wanted:?}");
        assert_eq!(
            (landed.x, landed.y, landed.z),
            (wanted.x, wanted.y - f64::from(scanned), wanted.z)
        );
        assert!((64.0..65.0).contains(&landed.y), "{landed:?}");
        assert_eq!(player.random.state(), expected.state());
        assert_eq!(player.motion.fall_distance, 0.0);
        assert!(player.cooldowns.is_on_cooldown(items::CHORUS_FRUIT, None));
        let teleport_id = player.teleport.latest_id;
        crate::movement::on_accept_teleportation(&mut region, id, teleport_id, landed, (0.0, 0.0));
        assert_eq!(region.players[&id].position(), landed);
        // 改坏确认：把 y、z 两次取数对调，落点就和实际不同。
        // Break check: swapping the y and z draws gives a different spot.
        let x = swapped.next_double();
        let z = swapped.next_double();
        let y = swapped.next_double();
        let mut draws = [x, y, z].into_iter();
        let wrong = mc_bamboo_blocks::entity::mob::random_teleport::consume_attempt(
            start_at,
            16.0,
            facts.min_y,
            facts.logical_height,
            &mut || draws.next().unwrap_or(0.0),
        );
        assert_ne!((wrong.x, wrong.z), (landed.x, landed.z));
    }

    #[test]
    fn golden_apple_applies_its_official_effects() {
        let (mut region, id) = region_with_item(items::GOLDEN_APPLE, 1);
        assert!(start(&mut region, id, Hand::Main));
        for _ in 0..32 {
            tick(&mut region);
        }
        // 官方金苹果：伤害吸收 I + 再生 II。
        assert!(region.players[&id].effects.has(mob_effect::ABSORPTION));
        assert!(region.players[&id].effects.has(mob_effect::REGENERATION));
        assert_eq!(
            region.players[&id]
                .effects
                .amplifier(mob_effect::REGENERATION),
            Some(1)
        );
    }

    fn ominous_bottle(amplifier: i32) -> ItemStack {
        let mut patch = mc_bamboo_protocol::components::ComponentPatch::new();
        patch.put(
            kinds::OMINOUS_BOTTLE_AMPLIFIER,
            mc_bamboo_protocol::components::PatchEntry::Set(
                ComponentValue::OminousBottleAmplifier(amplifier),
            ),
        );
        let (added, removed) = patch.to_opaque();
        ItemStack {
            added,
            removed,
            ..ItemStack::new(items::OMINOUS_BOTTLE, 1)
        }
    }

    /// 喝不祥之瓶按 `OminousBottleAmplifier.onConsume` 给 BAD_OMEN。
    #[test]
    fn drinking_an_ominous_bottle_gives_bad_omen() {
        let (mut region, id) = region_with_item(items::OMINOUS_BOTTLE, 1);
        let slot = region.players[&id].inventory.hand_slot(Hand::Main);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = ominous_bottle(0);
        complete(&mut region, id, Hand::Main, items::OMINOUS_BOTTLE);
        let instance = region.players[&id]
            .effects
            .get(mob_effect::BAD_OMEN)
            .expect("bad omen");
        assert_eq!(instance.effect, mob_effect::BAD_OMEN);
        assert_eq!(instance.duration, 120000);
        assert_eq!(instance.amplifier, 0);
        assert!(!instance.ambient);
        assert!(!instance.visible);
        assert!(instance.show_icon);
    }

    /// 不祥之瓶的 `play_sound` 消耗效果：在玩家所在方块中心放一次 `item.ominous_bottle.dispose`
    /// （玩家类别、音量音高 1），喝的人自己也收到。
    ///
    /// The ominous bottle's `play_sound` consume effect: one `item.ominous_bottle.dispose` at
    /// the centre of the player's block (players category, volume and pitch 1), heard by the
    /// drinker too.
    #[test]
    fn an_ominous_bottle_plays_its_dispose_sound_at_the_block_centre() {
        use mc_bamboo_protocol::codec::Reader;
        let (mut region, id) = region_with_item(items::OMINOUS_BOTTLE, 1);
        let sink = crate::command::test_support::Sink::default();
        region.links.add(id, Box::new(sink.clone()));
        crate::player_move::place_player(&mut region, id, Vec3::new(3.25, 64.0, -1.75));
        let slot = region.players[&id].inventory.hand_slot(Hand::Main);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = ominous_bottle(1);
        sink.take_frames();
        complete(&mut region, id, Hand::Main, items::OMINOUS_BOTTLE);
        region.links.flush();
        let dispose = i32::from(mc_bamboo_data::sounds::sound_event(
            "minecraft:item.ominous_bottle.dispose",
        ));
        let sounds: Vec<_> = sink
            .take_frames()
            .into_iter()
            .filter(|(packet, _)| *packet == mc_bamboo_data::packets::play::clientbound::SOUND)
            .map(|(_, body)| {
                let mut reader = Reader::new(&body);
                let sound = reader.varint().unwrap() - 1;
                let source = reader.varint().unwrap();
                let xyz = [
                    reader.i32().unwrap(),
                    reader.i32().unwrap(),
                    reader.i32().unwrap(),
                ];
                let volume = reader.f32().unwrap();
                let pitch = reader.f32().unwrap();
                (sound, source, xyz, volume, pitch)
            })
            .collect();
        // 先是 `OminousBottleAmplifier` 加上不祥之兆时 `MobEffect.onEffectAdded` 在玩家确切位置
        // 放的音效，再是消耗效果的破瓶声。
        // First the sound `MobEffect.onEffectAdded` plays at the exact position when
        // `OminousBottleAmplifier` adds bad omen, then the consume effect's dispose sound.
        let players = i32::from(mc_bamboo_data::sounds::PLAYERS.id());
        let bad_omen = i32::from(mc_bamboo_data::sounds::sound_event(
            "minecraft:event.mob_effect.bad_omen",
        ));
        assert_eq!(
            sounds,
            vec![
                (bad_omen, players, [26, 512, -14], 1.0, 1.0),
                (dispose, players, [28, 516, -12], 1.0, 1.0),
            ]
        );
    }

    /// 蜂蜜瓶的 `remove_effects`（`minecraft:poison`）只解中毒，别的效果留着。
    ///
    /// The honey bottle's `remove_effects` (`minecraft:poison`) cures poison only and keeps
    /// other effects.
    #[test]
    fn a_honey_bottle_cures_poison_and_nothing_else() {
        use mc_bamboo_blocks::entity::mob::effects::EffectInstance;
        let (mut region, id) = region_with_item(items::HONEY_BOTTLE, 1);
        for effect in [mob_effect::POISON, mob_effect::SPEED] {
            crate::player_effects::give(&mut region, id, EffectInstance::new(effect, 200));
        }
        region.pending_triggers.clear();
        complete(&mut region, id, Hand::Main, items::HONEY_BOTTLE);
        let effects = &region.players[&id].effects;
        assert!(!effects.has(mob_effect::POISON));
        assert!(effects.has(mob_effect::SPEED));
        // `removeEffect` → `ServerPlayer.onEffectsRemoved` → `EFFECTS_CHANGED`。
        assert!(
            region
                .pending_triggers
                .iter()
                .any(|event| event.trigger == "minecraft:effects_changed")
        );
    }

    /// 这条线程上到现在为止的 `causeUseVibration` 调用（[`crate::player_fishing`] 的测试记录）。
    ///
    /// The `causeUseVibration` calls on this thread so far, as recorded by the test hook in
    /// [`crate::player_fishing`].
    fn use_vibrations() -> Vec<mc_bamboo_blocks::game_event::GameEvent> {
        crate::player_fishing::tests::take_use_vibrations()
            .into_iter()
            .map(|(event, _)| event)
            .collect()
    }

    /// 走右键包和松手包的处理函数，每刻跑消耗和武器两段使用推进。
    ///
    /// Drives the use-item and release packet handlers and runs both per-tick use updates.
    fn use_item_request(region: &mut Region, id: PlayerId) {
        crate::interaction::on_use_item(region, id, Hand::Main, 1, (0.0, 0.0));
    }

    fn player_action(region: &mut Region, id: PlayerId, kind: PlayerActionKind) {
        crate::interaction::on_player_action(
            region,
            id,
            kind,
            mc_bamboo_core::BlockPos::new(0, 0, 0),
            mc_bamboo_core::Direction::Down,
            0,
        );
    }

    fn use_ticks(region: &mut Region, ticks: usize) {
        for _ in 0..ticks {
            tick(region);
            crate::player_weapon::tick(region);
        }
    }

    /// 真正发出去的 `causeUseVibration`（栈带 `use_effects`）：空栈读不到组件，官方不发。
    ///
    /// The `causeUseVibration` calls that really emit: an empty stack has no components and
    /// vanilla emits nothing for it.
    fn emitted_use_vibrations() -> Vec<mc_bamboo_blocks::game_event::GameEvent> {
        crate::player_fishing::tests::take_use_vibrations()
            .into_iter()
            .filter(|(_, stack)| mc_bamboo_blocks::world::use_vibrations(stack))
            .map(|(event, _)| event)
            .collect()
    }

    /// 举盾（`Item.use` 的 `BLOCKS_ATTACKS` 一支 → `startUsingItem`）发 `ITEM_INTERACT_START`，
    /// 松手（`releaseUsingItem` → `stopUsingItem`）发 `ITEM_INTERACT_FINISH`。末影之眼在扔之前
    /// 也 `startUsingItem`，时长 0、不会自己结束，松手时才停：手里还剩眼就发
    /// `ITEM_INTERACT_FINISH`；扔掉的是最后一个时官方的 `useItem` 已经扣空，不发。
    ///
    /// Raising a shield (the `BLOCKS_ATTACKS` branch of `Item.use` → `startUsingItem`) emits
    /// `ITEM_INTERACT_START`, and letting go (`releaseUsingItem` → `stopUsingItem`) emits
    /// `ITEM_INTERACT_FINISH`. An eye of ender also calls `startUsingItem` before the throw,
    /// with a zero duration that never ends on its own, so use stops on release: with eyes
    /// left in hand that emits `ITEM_INTERACT_FINISH`; after throwing the last one vanilla's
    /// `useItem` is already empty and nothing is emitted.
    #[test]
    fn raising_and_lowering_items_emits_interact_start_and_finish() {
        use mc_bamboo_blocks::game_event::GameEvent;
        for (item, count, left) in [
            (items::SHIELD, 1, 1),
            (items::ENDER_EYE, 2, 1),
            (items::ENDER_EYE, 1, 0),
        ] {
            let (mut region, id) = region_with_item(item, count);
            let _ = emitted_use_vibrations();
            use_item_request(&mut region, id);
            assert_eq!(
                emitted_use_vibrations(),
                vec![GameEvent::ItemInteractStart],
                "{item} starts"
            );
            use_ticks(&mut region, 40);
            let player = &region.players[&id];
            assert!(
                player.use_item.is_some() || player.weapon_use.is_some(),
                "{item} is still in use"
            );
            assert_eq!(player.inventory.held(Hand::Main).count, left, "{item}");
            assert!(emitted_use_vibrations().is_empty(), "{item} in use");
            player_action(&mut region, id, PlayerActionKind::ReleaseUseItem);
            let finish = if left > 0 {
                vec![GameEvent::ItemInteractFinish]
            } else {
                vec![]
            };
            assert_eq!(emitted_use_vibrations(), finish, "{item} x{count} finishes");
            let player = &region.players[&id];
            assert!(player.use_item.is_none() && player.weapon_use.is_none());
        }
    }

    /// `ServerPlayer.drop(boolean)`：整堆丢掉正在吃的面包，官方的 `useItem` 被扣空，
    /// `stopUsingItem` 当场停用但空栈不发 `ITEM_INTERACT_FINISH`；只丢一个时接着吃。
    ///
    /// `ServerPlayer.drop(boolean)`: dropping the whole stack of bread being eaten empties
    /// vanilla's `useItem`, so `stopUsingItem` stops at once without `ITEM_INTERACT_FINISH`;
    /// dropping one of them keeps eating.
    #[test]
    fn dropping_the_stack_in_use_stops_without_a_finish_event() {
        use mc_bamboo_blocks::game_event::GameEvent;
        for (kind, still_using) in [
            (PlayerActionKind::DropAllItems, false),
            (PlayerActionKind::DropItem, true),
        ] {
            let (mut region, id) = region_with_item(items::BREAD, 3);
            region.players.get_mut(&id).unwrap().health.food.food_level = 10;
            let _ = emitted_use_vibrations();
            use_item_request(&mut region, id);
            assert_eq!(emitted_use_vibrations(), vec![GameEvent::ItemInteractStart]);
            player_action(&mut region, id, kind);
            use_ticks(&mut region, 2);
            assert_eq!(
                region.players[&id].use_item.is_some(),
                still_using,
                "{kind:?}"
            );
            assert!(emitted_use_vibrations().is_empty(), "{kind:?}");
        }
    }

    /// `LivingEntity.stopUsingItem` 对着吃之前的那个栈对象发 `ITEM_INTERACT_FINISH`：
    /// 生存吃掉最后一个把它扣空了就不发，一叠里还剩就发。
    ///
    /// `LivingEntity.stopUsingItem` emits `ITEM_INTERACT_FINISH` for the very stack object
    /// that was eaten from: nothing once survival ate the last one, one while some remain.
    #[test]
    fn eating_the_last_item_skips_the_finish_event() {
        use mc_bamboo_blocks::game_event::GameEvent;
        for (count, wanted) in [(1, vec![]), (2, vec![GameEvent::ItemInteractFinish])] {
            let (mut region, id) = region_with_item(items::BREAD, count);
            region.players.get_mut(&id).unwrap().health.food.food_level = 10;
            let _ = use_vibrations();
            assert!(start(&mut region, id, Hand::Main));
            assert_eq!(use_vibrations(), vec![GameEvent::ItemInteractStart]);
            for _ in 0..32 {
                tick(&mut region);
            }
            assert_eq!(use_vibrations(), wanted, "count {count}");
            assert_eq!(
                region.players[&id].inventory.held(Hand::Main).count,
                count - 1
            );
        }
    }

    /// `ItemStack.consume` 在创造模式（`hasInfiniteMaterials`）不扣，`UseRemainder` 也原样
    /// 返回：牛奶桶还在手里，不多出空桶，栈没空所以有 `ITEM_INTERACT_FINISH`。
    ///
    /// `ItemStack.consume` takes nothing in creative (`hasInfiniteMaterials`) and
    /// `UseRemainder` hands the stack back: the milk bucket stays, no empty bucket appears,
    /// and the stack not being empty means `ITEM_INTERACT_FINISH`.
    #[test]
    fn creative_drinking_keeps_the_item_and_gives_no_remainder() {
        use mc_bamboo_blocks::game_event::GameEvent;
        let (mut region, id) = region_with_item(items::MILK_BUCKET, 1);
        region.players.get_mut(&id).unwrap().game_mode = GameMode::Creative;
        assert!(start(&mut region, id, Hand::Main));
        let _ = use_vibrations();
        for _ in 0..32 {
            tick(&mut region);
        }
        assert_eq!(use_vibrations(), vec![GameEvent::ItemInteractFinish]);
        let inventory = &region.players[&id].inventory;
        assert_eq!(inventory.held(Hand::Main).item, items::MILK_BUCKET);
        assert_eq!(inventory.held(Hand::Main).count, 1);
        assert!(
            inventory
                .slots
                .iter()
                .all(|stack| stack.item != items::BUCKET)
        );
    }

    /// `UseRemainder.convertIntoRemainder` 在栈没扣空时把剩余物交给
    /// `handleExtraItemsCreatedOnUse`（进背包）：四瓶蜂蜜喝一瓶，手里三瓶，背包多一个玻璃瓶。
    ///
    /// `UseRemainder.convertIntoRemainder` hands the remainder to
    /// `handleExtraItemsCreatedOnUse` (into the inventory) while the stack is not empty:
    /// one of four honey bottles drunk leaves three in hand and a glass bottle in the bag.
    #[test]
    fn a_remainder_of_a_stack_goes_into_the_inventory() {
        let (mut region, id) = region_with_item(items::HONEY_BOTTLE, 4);
        assert!(start(&mut region, id, Hand::Main));
        for _ in 0..40 {
            tick(&mut region);
        }
        let inventory = &region.players[&id].inventory;
        assert_eq!(inventory.held(Hand::Main).item, items::HONEY_BOTTLE);
        assert_eq!(inventory.held(Hand::Main).count, 3);
        let bottles: i32 = inventory
            .slots
            .iter()
            .filter(|stack| stack.item == items::GLASS_BOTTLE)
            .map(|stack| stack.count)
            .sum();
        assert_eq!(bottles, 1);
    }

    /// 带等级的瓶子把 amplifier 原样传过去。
    #[test]
    fn ominous_bottle_amplifier_is_carried_over() {
        let (mut region, id) = region_with_item(items::OMINOUS_BOTTLE, 1);
        let slot = region.players[&id].inventory.hand_slot(Hand::Main);
        region.players.get_mut(&id).unwrap().inventory.slots[slot] = ominous_bottle(3);
        complete(&mut region, id, Hand::Main, items::OMINOUS_BOTTLE);
        assert_eq!(
            region.players[&id].effects.amplifier(mob_effect::BAD_OMEN),
            Some(3)
        );
        // 改坏确认：把等级写死成 0 会翻。
        assert_ne!(
            region.players[&id].effects.amplifier(mob_effect::BAD_OMEN),
            Some(0)
        );
    }

    /// 手里这瓶药水，`custom` 是 `/give` 那种自定义效果，`scale` 是 `potion_duration_scale`。
    ///
    /// A held potion; `custom` are `/give`-style custom effects and `scale` is
    /// `potion_duration_scale`.
    fn drink(potion: i32, custom: Vec<(i32, i32)>, scale: Option<f32>) -> Player {
        use mc_bamboo_protocol::components::{
            PatchEntry,
            value::{EffectDetails, MobEffectInstance},
        };
        let (mut region, id) = region_with_item(items::POTION, 1);
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::POTION_CONTENTS,
            PatchEntry::Set(ComponentValue::PotionContents {
                potion: Some(potion),
                custom_color: None,
                custom_effects: custom
                    .into_iter()
                    .map(|(effect, duration)| MobEffectInstance {
                        effect,
                        details: EffectDetails {
                            amplifier: 0,
                            duration,
                            ambient: false,
                            show_particles: true,
                            show_icon: true,
                            hidden_effect: None,
                        },
                    })
                    .collect(),
                custom_name: None,
            }),
        );
        if let Some(scale) = scale {
            patch.put(
                kinds::POTION_DURATION_SCALE,
                PatchEntry::Set(ComponentValue::PotionDurationScale(scale)),
            );
        }
        let (added, removed) = patch.to_opaque();
        let player = region.players.get_mut(&id).unwrap();
        player.motion.mark_loaded();
        player.health.health = 10.0;
        let slot = player.inventory.hand_slot(Hand::Main);
        player.inventory.slots[slot].added = added;
        player.inventory.slots[slot].removed = removed;
        assert!(start(&mut region, id, Hand::Main));
        for _ in 0..32 {
            tick(&mut region);
        }
        let player = *region.players.remove(&id).unwrap();
        assert_eq!(
            player.inventory.held(Hand::Main).item,
            items::GLASS_BOTTLE,
            "喝完留下玻璃瓶"
        );
        player
    }

    /// `PotionContents.onConsume` → `applyToLivingEntity`：喝药水先得到药水自带的效果
    /// （`Potions` 里的时长和等级），再是自定义效果，时长都乘 `potion_duration_scale`；治疗
    /// 当场加 `4 << 等级` 点，伤害当场扣 `6 << 等级` 点（`HealOrHarmMobEffect`）。
    ///
    /// `PotionContents.onConsume` → `applyToLivingEntity`: drinking gives the potion's own
    /// effects (durations and levels from `Potions`), then the custom ones, all scaled by
    /// `potion_duration_scale`; healing adds `4 << amplifier` at once and harming takes
    /// `6 << amplifier` (`HealOrHarmMobEffect`).
    #[test]
    fn drinking_a_potion_gives_its_own_effects() {
        use mc_bamboo_data::registries::potion;
        let effects = |player: &Player| {
            let mut list: Vec<_> = player
                .effects
                .iter()
                .map(|effect| (effect.effect, effect.duration, effect.amplifier))
                .collect();
            list.sort_unstable();
            list
        };

        let swift = drink(potion::SWIFTNESS, Vec::new(), None);
        assert_eq!(effects(&swift), [(mob_effect::SPEED, 3600, 0)]);

        let turtle = drink(potion::TURTLE_MASTER, Vec::new(), None);
        let mut expected = [
            (mob_effect::SLOWNESS, 400, 3),
            (mob_effect::RESISTANCE, 400, 2),
        ];
        expected.sort_unstable();
        assert_eq!(effects(&turtle), expected);

        let scaled = drink(
            potion::SWIFTNESS,
            vec![(mob_effect::HASTE, 1000)],
            Some(0.25),
        );
        assert_eq!(
            effects(&scaled),
            [(mob_effect::SPEED, 900, 0), (mob_effect::HASTE, 250, 0)]
        );

        assert_eq!(drink(potion::HEALING, Vec::new(), None).health.health, 14.0);
        assert_eq!(drink(potion::HARMING, Vec::new(), None).health.health, 4.0);
        assert_eq!(effects(&drink(potion::WATER, Vec::new(), None)), []);
    }

    /// `SuspiciousStewEffects.onConsume` 一律 `addEffect`：蒲公英炖菜的饱和是 7 刻
    /// （`Blocks` 里 `new FlowerBlock(SATURATION, 0.35F, …)`），`SaturationMobEffect` 每刻
    /// `eat(1, 1.0)`，一共补 7 点饥饿。
    ///
    /// `SuspiciousStewEffects.onConsume` always uses `addEffect`: a dandelion stew's saturation
    /// lasts 7 ticks (`new FlowerBlock(SATURATION, 0.35F, …)` in `Blocks`) and
    /// `SaturationMobEffect` runs `eat(1, 1.0)` each tick, 7 points of food in all.
    #[test]
    fn a_saturation_stew_feeds_for_every_tick_it_lasts() {
        use mc_bamboo_protocol::components::{PatchEntry, value::StewEffect};
        let (mut region, id) = region_with_item(items::SUSPICIOUS_STEW, 1);
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::SUSPICIOUS_STEW_EFFECTS,
            PatchEntry::Set(ComponentValue::SuspiciousStewEffects(vec![StewEffect {
                effect: mob_effect::SATURATION,
                duration: 7,
            }])),
        );
        let (added, removed) = patch.to_opaque();
        {
            let player = region.players.get_mut(&id).unwrap();
            player.health.food.food_level = 2;
            let slot = player.inventory.hand_slot(Hand::Main);
            player.inventory.slots[slot].added = added;
            player.inventory.slots[slot].removed = removed;
        }
        assert!(start(&mut region, id, Hand::Main));
        for _ in 0..32 {
            tick(&mut region);
        }
        // 炖菜本身 6 点。 / The stew itself is 6 points.
        assert_eq!(region.players[&id].health.food.food_level, 8);
        for _ in 0..20 {
            crate::player_effects::tick(&mut region);
        }
        assert_eq!(region.players[&id].health.food.food_level, 15);
    }
}
