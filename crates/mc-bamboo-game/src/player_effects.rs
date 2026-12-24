//! 玩家的效果：`LivingEntity.tickEffects` 的每刻推进、持续效果的落地、
//! `ServerPlayer.onEffectAdded/Updated/Removed` 的出站包，以及进服 / 重生的补发。
//!
//! 状态和计时都在 [`mc_bamboo_blocks::entity::mob::effects`] 里，玩家和生物共用。
//! 这里只把效果事件翻译成 `Region` 的改动和包字节，不改生物层的公式。
//!
//! Player effects: the per-tick advance of `LivingEntity.tickEffects`, the
//! continuous-effect actions, `ServerPlayer.onEffectAdded/Updated/Removed`
//! packets, and the re-sync after joining or respawning. The state lives in
//! the shared mob-effect module; this file only translates its events.

use mc_bamboo_blocks::entity::hooks::{self, EntityHooks, Subject};
use mc_bamboo_blocks::entity::mob::{
    DamageKind, DamageSource,
    effects::{EffectAction, EffectChange, EffectInstance, EffectState},
};
use mc_bamboo_data::{registries::mob_effect, sounds};
use mc_bamboo_protocol::packet::play::{RemoveMobEffect, Sound, UpdateMobEffect};

use crate::{inbound::PlayerId, player::Player, region::Region};

#[inline]
fn change<R>(hooks: &EntityHooks, player: &mut Player, apply: impl FnOnce(&mut Player) -> R) -> R {
    if hooks.mask & hooks::POTION == 0 {
        return apply(player);
    }
    let subject = Subject {
        uid: player.id.0,
        uuid: *player.uuid.as_bytes(),
        kind: mc_bamboo_data::registries::entity_type::PLAYER,
        position: player.position(),
    };
    hooks.player_effect_scope(subject, || apply(player))
}

/// 一次施加效果的动作。`visible` / `ambient` / `show_icon` 由调用方填好。
///
/// One effect application; flags come from the caller.
pub(crate) fn give(region: &mut Region, id: PlayerId, instance: EffectInstance) -> bool {
    give_from(region, id, instance, None)
}

/// `LivingEntity.addEffect(effect, source)`：同 [`give`]，`EffectsChangedTrigger` 带上来源
/// 实体。
///
/// `LivingEntity.addEffect(effect, source)`: as [`give`], with the source entity on the
/// `EffectsChangedTrigger`.
pub(crate) fn give_from(
    region: &mut Region,
    id: PlayerId,
    instance: EffectInstance,
    source: Option<mc_bamboo_blocks::entity::mob::effects::EffectSource>,
) -> bool {
    let effect = instance.effect;
    let changed = give_in(
        &region.entities.hooks,
        &mut region.players,
        &mut region.links,
        id,
        instance,
    );
    // `MobEffect.onEffectAdded`：三种不祥之兆带 `soundOnAdded`，
    // 按官方 `Level.playSound(null, x, y, z, sound, PLAYERS, 1, 1)` 发一份。
    //
    // `MobEffect.onEffectAdded`: the three omen effects carry `soundOnAdded`,
    // sent through official `Level.playSound(null, ..., PLAYERS, 1, 1)`.
    if changed && let Some(name) = apply_effect_sound(effect) {
        let Some(player) = region.players.get(&id) else {
            return changed;
        };
        let at = player.position();
        let packet = Sound {
            sound: i32::from(sounds::sound_event(name)),
            inline: None,
            source: sounds::PLAYERS,
            x: at.x,
            y: at.y,
            z: at.z,
            volume: 1.0,
            pitch: 1.0,
            seed: region.sound_seed_generator.source().next_long(),
        };
        crate::interaction::send_sound(region, None, &packet);
    }
    if changed {
        let source = crate::advancement_triggers::effect_source_descriptor_in(
            &region.players,
            &region.entities,
            region.facts.key,
            source,
        );
        record_effects_changed_from(region, id, source);
    }
    changed
}

/// 官方 `ServerPlayer.onEffectAdded/Updated/Removed` 里的
/// `EffectsChangedTrigger.trigger(player, source)`：事件带玩家此刻的全部效果。移除和到期
/// 没有来源（官方写了 `source` 条件的判据这时不匹配）。
///
/// `EffectsChangedTrigger.trigger(player, source)` from vanilla
/// `ServerPlayer.onEffectAdded/Updated/Removed`: the event carries all the player's effects
/// now. Removal and expiry have no source (criteria with a `source` condition then fail, as in
/// vanilla).
pub(crate) fn record_effects_changed(region: &mut Region, id: PlayerId) {
    record_effects_changed_from(region, id, None);
}

/// `Axolotl.applySupportingEffects(player)`：再生为空或不到 2400 刻就换成
/// `min(2400, 100 + 剩余)` 刻的再生 I（来源是这只美西螈），再去掉挖掘疲劳。
///
/// `Axolotl.applySupportingEffects(player)`: with no regeneration or one ending within 2399
/// ticks, give regeneration I for `min(2400, 100 + remaining)` ticks (sourced from this
/// axolotl), then remove mining fatigue.
pub(crate) fn axolotl_support(
    region: &mut Region,
    id: PlayerId,
    axolotl: mc_bamboo_blocks::entity::mob::effects::EffectSource,
) {
    let Some(player) = region.players.get(&id) else {
        return;
    };
    let regeneration = player.effects.get(mob_effect::REGENERATION);
    // `endsWithin(2399)`：不是无限时长且剩余不超过 2399 刻。
    // `endsWithin(2399)`: not infinite and at most 2399 ticks left.
    let topped = regeneration.is_none_or(|effect| effect.duration != -1 && effect.duration <= 2399);
    if topped {
        let remaining = regeneration.map_or(0, |effect| effect.duration);
        give_from(
            region,
            id,
            EffectInstance::new(mob_effect::REGENERATION, 2400.min(100 + remaining)),
            Some(axolotl),
        );
    }
    clear(region, id, Some(mob_effect::MINING_FATIGUE));
}

/// 同 [`record_effects_changed`]，带上来源实体的描述。
///
/// As [`record_effects_changed`], with the source entity's description.
fn record_effects_changed_from(
    region: &mut Region,
    id: PlayerId,
    source: Option<serde_json::Value>,
) {
    let Some(mut payload) = region
        .players
        .get(&id)
        .map(|player| effects_payload(player))
    else {
        return;
    };
    if let Some(source) = source {
        payload["source"] = source;
    }
    crate::advancement_triggers::record(region, id, "minecraft:effects_changed", payload);
}

/// `EffectsChangedTrigger` 的事件：`getActiveEffectsMap()` 里每个效果的 ID、等级、剩余时长、
/// `ambient` 和 `visible`（藏在下层的效果不算）。
///
/// The `EffectsChangedTrigger` event: id, amplifier, remaining duration, `ambient` and
/// `visible` of each effect in `getActiveEffectsMap()` (hidden lower layers excluded).
pub(crate) fn effects_payload(player: &Player) -> serde_json::Value {
    let effects: Vec<serde_json::Value> = player
        .effects
        .iter()
        .filter_map(|instance| {
            let id = mob_effect::name_of(instance.effect)?;
            Some(serde_json::json!({
                "id": id,
                "amplifier": instance.amplifier,
                "duration": instance.duration,
                "ambient": instance.ambient,
                "visible": instance.visible,
            }))
        })
        .collect();
    serde_json::json!({ "effects": effects })
}

/// `MobEffects` 里带 `withSoundOnAdded` 的效果名。
///
/// Effect names registered with `withSoundOnAdded` in `MobEffects`.
fn apply_effect_sound(effect: i32) -> Option<&'static str> {
    match effect {
        mob_effect::BAD_OMEN => Some("minecraft:event.mob_effect.bad_omen"),
        mob_effect::RAID_OMEN => Some("minecraft:event.mob_effect.raid_omen"),
        mob_effect::TRIAL_OMEN => Some("minecraft:event.mob_effect.trial_omen"),
        _ => None,
    }
}

/// 不借用整张 `Region` 的施加入口，供精确驱动的 `RegionLevel` 当场落地药水效果。
///
/// Variant of [`give`] taking split player/link borrows so the precise driver's
/// `RegionLevel` can apply effects immediately.
pub(crate) fn give_in(
    hooks: &EntityHooks,
    players: &mut crate::player::PlayerMap,
    links: &mut crate::links::Links,
    id: PlayerId,
    instance: EffectInstance,
) -> bool {
    let Some(player) = players.get_mut(&id) else {
        return false;
    };
    let events = change(hooks, player, |player| player.effects.add(instance));
    let changed = !events.changes.is_empty();
    send_changes_in(players, links, id, &events.changes);
    if events.metadata_dirty
        && let Some(player) = players.get_mut(&id)
    {
        player.sync.metadata_dirty = true;
    }
    if events.attributes_changed
        && let Some(player) = players.get_mut(&id)
    {
        refresh_player_limits(player);
    }
    for tick in &events.actions {
        if let EffectAction::Absorption(amount) = tick.action
            && let Some(player) = players.get_mut(&id)
        {
            start_absorption(player, amount);
        }
    }
    changed
}

/// `HolderSet<MobEffect>` 里的效果：直接列出的按列出顺序，标签按注册表顺序。
///
/// The effects in a `HolderSet<MobEffect>`: listed ids in list order, a tag in registry
/// order.
pub(crate) fn holder_set_effects(
    effects: &mc_bamboo_protocol::components::cursor::HolderSet,
) -> Vec<i32> {
    use mc_bamboo_protocol::components::cursor::HolderSet;
    match effects {
        HolderSet::Ids(ids) => ids.clone(),
        HolderSet::Tag(name) => {
            let total = i32::try_from(mc_bamboo_data::registries::mob_effect::TOTAL).unwrap_or(0);
            (0..total)
                .filter(|&effect| mc_bamboo_data::in_tag("minecraft:mob_effect", name, effect))
                .collect()
        }
    }
}

/// `LivingEntity.removeEffect` / `removeAllEffects`（`effect` 为 `None`），不借整张
/// `Region`：受伤链路里不死图腾清效果用。返回有没有清掉东西。
///
/// `LivingEntity.removeEffect` / `removeAllEffects` (`effect` is `None`) on split borrows,
/// used by the totem on the hurt path. Returns whether anything was removed.
pub(crate) fn clear_in(
    hooks: &EntityHooks,
    players: &mut crate::player::PlayerMap,
    links: &mut crate::links::Links,
    id: PlayerId,
    effect: Option<i32>,
) -> bool {
    let Some(player) = players.get_mut(&id) else {
        return false;
    };
    let events = change(hooks, player, |player| match effect {
        Some(effect) => player.effects.remove(effect),
        None => player.effects.remove_all(),
    });
    let changed = !events.changes.is_empty();
    send_changes_in(players, links, id, &events.changes);
    if let Some(player) = players.get_mut(&id) {
        if events.metadata_dirty {
            player.sync.metadata_dirty = true;
        }
        if events.attributes_changed {
            refresh_player_limits(player);
        }
    }
    changed
}

/// 清一个或全部效果。
///
/// Removes one effect or all of them.
pub(crate) fn clear(region: &mut Region, id: PlayerId, effect: Option<i32>) -> bool {
    let Some(player) = region.players.get_mut(&id) else {
        return false;
    };
    let events = change(&region.entities.hooks, player, |player| match effect {
        Some(effect) => player.effects.remove(effect),
        None => player.effects.remove_all(),
    });
    let changed = !events.changes.is_empty();
    send_changes(region, id, &events.changes);
    if events.metadata_dirty {
        mark_metadata_dirty(region, id);
    }
    if events.attributes_changed {
        refresh_limits(region, id);
    }
    if changed {
        // 官方 `onEffectsRemoved` 也触发 `EffectsChangedTrigger`。
        // Vanilla `onEffectsRemoved` fires `EffectsChangedTrigger` too.
        record_effects_changed(region, id);
    }
    changed
}

/// `MobEffect.applyInstantaneousEffect`：药水 / consume_effects 的瞬间效果当场结算。
///
/// `MobEffect.applyInstantaneousEffect` for potions and consume effects.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn apply_instantaneous(region: &mut Region, id: PlayerId, effect: i32, amplifier: i32) {
    let Some(player) = region.players.get_mut(&id) else {
        return;
    };
    let events = player.effects.apply_instantaneous(effect, amplifier);
    for tick in &events.actions {
        apply_action(region, id, tick.effect, tick.action);
    }
}

/// `ServerPlayer.onEffectAdded/Updated/Removed` 和 `onEffectsRemoved` 的包。
/// 新增时 `blend = true`，更新时 `false`。
///
/// The `ServerPlayer` effect packets; additions blend, updates do not.
fn send_changes(region: &mut Region, id: PlayerId, changes: &[EffectChange]) {
    send_changes_in(&mut region.players, &mut region.links, id, changes);
}

fn send_changes_in(
    players: &mut crate::player::PlayerMap,
    links: &mut crate::links::Links,
    id: PlayerId,
    changes: &[EffectChange],
) {
    // `ServerPlayer.onEffectAdded` 新加上漂浮时记下刻数和位置，`onEffectsRemoved` 去掉漂浮时
    // 清掉（`LEVITATION` 触发器用）；更新不动。
    // `ServerPlayer.onEffectAdded` records the tick and position when levitation is newly
    // added and `onEffectsRemoved` clears them (for the `LEVITATION` trigger); updates
    // leave them alone.
    if let Some(player) = players.get_mut(&id) {
        for &change in changes {
            match change {
                EffectChange::Added(effect) if effect == mob_effect::LEVITATION => {
                    player.trigger_tracking.levitation =
                        Some((player.entity_ticks, player.position()));
                }
                EffectChange::Removed(effect) if effect == mob_effect::LEVITATION => {
                    player.trigger_tracking.levitation = None;
                }
                _ => {}
            }
        }
    }
    for &change in changes {
        match change {
            EffectChange::Removed(effect) => {
                links.send(
                    id,
                    &RemoveMobEffect {
                        entity_id: id.0,
                        effect,
                    },
                );
            }
            EffectChange::Added(effect) | EffectChange::Updated(effect) => {
                let Some(instance) = players
                    .get(&id)
                    .and_then(|player| player.effects.get(effect))
                else {
                    continue;
                };
                links.send(
                    id,
                    &UpdateMobEffect {
                        entity_id: id.0,
                        effect,
                        amplifier: instance.amplifier,
                        duration: instance.duration,
                        ambient: instance.ambient,
                        visible: instance.visible,
                        show_icon: instance.show_icon,
                        blend: matches!(change, EffectChange::Added(_)),
                    },
                );
            }
        }
    }
}

/// `PlayerList.sendActivePlayerEffects`：进服和重生时按效果表顺序补发
/// 全部 `update_mob_effect`（`blend = false`）。
///
/// `PlayerList.sendActivePlayerEffects`: re-send every active effect after
/// joining or respawning, without blending.
pub(crate) fn send_active(region: &mut Region, id: PlayerId) {
    let Some(instances) = region
        .players
        .get(&id)
        .map(|player| player.effects.entries())
    else {
        return;
    };
    for instance in instances {
        region.links.send(
            id,
            &UpdateMobEffect {
                entity_id: id.0,
                effect: instance.effect,
                amplifier: instance.amplifier,
                duration: instance.duration,
                ambient: instance.ambient,
                visible: instance.visible,
                show_icon: instance.show_icon,
                blend: false,
            },
        );
    }
}

/// 同步玩家当前的后处理效果。 / Synchronize current post-processing effects.
pub(crate) fn send_post_effects(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        sync_post_effects(&mut region.links, player);
    }
}

fn sync_post_effects(links: &mut crate::links::Links, player: &mut crate::player::Player) {
    player.post_effects_dirty = false;
    links.send(
        player.id,
        &mc_bamboo_protocol::packet::play::PostEffects(&player.post_effects),
    );
}

/// 每刻推进玩家的效果表：`LivingEntity.baseTick` 的 `tickEffects`。
/// 官方在 `Player.tick` 里、受伤冷却递减之后调用；这里接在 `player_hurt::tick`
/// 之后，治疗 / 伤害仍走同一个 `hurt_player` 入口。
///
/// One `LivingEntity.tickEffects` tick for every player. It runs after the
/// hurt-cooldown tick and routes healing/damage through `hurt_player`.
pub(crate) fn tick(region: &mut Region) {
    let ids: Vec<PlayerId> = region.players.keys().copied().collect();
    for id in ids {
        let Some(player) = region.players.get_mut(&id) else {
            continue;
        };
        if player.post_effects_dirty {
            sync_post_effects(&mut region.links, player);
        }
        if player.dead || player.spawn_pending.is_some() || player.effects.is_empty() {
            continue;
        }
        // 转换在扣时长之前执行，新插入的效果要留到下一刻再扣。
        // Conversion precedes the countdown. A newly inserted effect ticks next time.
        let player = if let Some(amplifier) = player.effects.amplifier(mob_effect::BAD_OMEN) {
            if crate::raid::bad_omen_check(region, id, amplifier) {
                continue;
            }
            let Some(player) = region.players.get_mut(&id) else {
                continue;
            };
            player
        } else {
            player
        };
        let state = EffectState {
            health: player.health.health,
            max_health: max_health(player),
            absorption: player.health.absorption,
        };
        let events = change(&region.entities.hooks, player, |player| {
            player.effects.tick(player.entity_ticks, state)
        });
        send_changes(region, id, &events.changes);
        // `tickEffects` 里每次 `onEffectsRemoved`（到期）/ `onEffectUpdated`（600 刻补发、
        // 隐藏效果接上）都让 `ServerPlayer` 触发一次 `EFFECTS_CHANGED`。
        // Each `onEffectsRemoved` (expiry) / `onEffectUpdated` (the 600-tick resend, a hidden
        // effect taking over) in `tickEffects` makes `ServerPlayer` fire `EFFECTS_CHANGED`.
        for _ in &events.changes {
            record_effects_changed(region, id);
        }
        for tick in &events.actions {
            apply_action(region, id, tick.effect, tick.action);
        }
        if events.metadata_dirty {
            mark_metadata_dirty(region, id);
        }
        if events.attributes_changed {
            refresh_limits(region, id);
        }
    }
}

/// 把一刻度效果动作写进玩家状态。伤害走完整的 `hurt_player` 链路。
///
/// Applies one tick's effect actions. Damage goes through the full hurt path.
fn apply_action(region: &mut Region, id: PlayerId, effect: i32, action: EffectAction) {
    match action {
        EffectAction::Heal(amount) | EffectAction::InstantHeal(amount) => {
            if let Some(player) = region.players.get_mut(&id) {
                let health = player.health.health;
                player.health.health = (health + amount).min(max_health(player));
            }
        }
        EffectAction::MagicDamage(amount) => {
            // `PoisonMobEffect`：血量高于 1 才真的打一次。
            let alive = region
                .players
                .get(&id)
                .is_some_and(|player| player.health.health > 1.0);
            if alive {
                hurt(region, id, DamageKind::Magic, amount);
            }
        }
        EffectAction::WitherDamage(amount) => hurt(region, id, DamageKind::Wither, amount),
        EffectAction::InstantDamage(amount) => hurt(region, id, DamageKind::Magic, amount),
        EffectAction::Exhaustion(amount) => {
            if let Some(player) = region.players.get_mut(&id) {
                player.health.food.exhaustion = (player.health.food.exhaustion + amount).min(40.0);
            }
        }
        EffectAction::Eat {
            nutrition,
            saturation,
        } => {
            eat(region, id, nutrition, saturation);
        }
        EffectAction::Absorption(amount) => {
            if let Some(player) = region.players.get_mut(&id) {
                start_absorption(player, amount);
            }
        }
        EffectAction::AbsorptionEnded => {
            clear(region, id, Some(effect));
        }
        // 不祥之兆已在效果迭代之前判定。
        // Bad omen was checked before iterating effects.
        EffectAction::BadOmenCheck(_) => {}
        EffectAction::RaidOmenTrigger(amplifier) => {
            crate::raid::raid_omen_expire(region, id, amplifier);
        }
    }
}

/// `FoodData.eat(int, float)`（饱和效果走这条）：
/// `food = min(food + n, 20)`，`saturation = min(saturation + n * s * 2, food_level)`。
pub(crate) fn eat(region: &mut Region, id: PlayerId, nutrition: i32, saturation: f32) {
    add_food(
        region,
        id,
        nutrition,
        nutrition.max(0) as f32 * saturation * 2.0,
    );
}

/// `FoodData.eat(FoodProperties)`：物品组件的 `saturation` 已经是
/// `nutrition * modifier * 2`，直接传给 `add`，不要再乘。
///
/// The item component's saturation is already `nutrition * modifier * 2`.
pub(crate) fn eat_food(region: &mut Region, id: PlayerId, nutrition: i32, saturation: f32) {
    add_food(region, id, nutrition, saturation);
}

fn add_food(region: &mut Region, id: PlayerId, nutrition: i32, saturation: f32) {
    if let Some(player) = region.players.get_mut(&id) {
        add_food_in(
            player,
            nutrition,
            saturation,
            region.hook_mask,
            &mut region.plugins,
            region.global.time.0,
        );
    }
}

fn add_food_in(
    player: &mut crate::player::Player,
    nutrition: i32,
    saturation: f32,
    mask: mc_bamboo_plugin::HookMask,
    plugins: &mut Option<Box<crate::plugin::IslandPlugins>>,
    now: i64,
) {
    let food = player.health.food;
    let level = food
        .food_level
        .saturating_add(nutrition.max(0))
        .clamp(0, 20);
    crate::plugin::set_food(
        mask,
        plugins,
        now,
        player,
        level,
        (food.saturation + saturation).clamp(0.0, level as f32),
    );
}

/// [`eat`] 只借这一名玩家的版本：方块交互途中（蛋糕）整张 `Region` 借不出来。
///
/// [`eat`] borrowing just the player, for a block interaction (cake) that cannot lend the
/// whole `Region`.
pub(crate) fn eat_in(
    player: &mut crate::player::Player,
    nutrition: i32,
    saturation: f32,
    mask: mc_bamboo_plugin::HookMask,
    plugins: &mut Option<Box<crate::plugin::IslandPlugins>>,
    now: i64,
) {
    add_food_in(
        player,
        nutrition,
        nutrition.max(0) as f32 * saturation * 2.0,
        mask,
        plugins,
        now,
    );
}

fn hurt(region: &mut Region, id: PlayerId, kind: DamageKind, amount: f32) {
    crate::player_hurt::hurt_player(
        region,
        id,
        DamageSource::environment(kind),
        amount,
        &mut None,
    );
}

/// `LivingEntity.getMaxHealth()`：直接读属性表里的 `Attributes.MAX_HEALTH` 再 `d2f`。
/// 生命提升（`minecraft:effect.health_boost`）、装备和永久修饰符都已经在属性表里。
///
/// `LivingEntity.getMaxHealth()`: `(float) getAttributeValue(MAX_HEALTH)`.
pub(crate) fn max_health(player: &Player) -> f32 {
    player
        .attributes
        .value(mc_bamboo_data::registries::attribute::MAX_HEALTH) as f32
}

fn mark_metadata_dirty(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        player.sync.metadata_dirty = true;
    }
}

/// 立即按当前效果表刷新属性修饰符并夹住血量上限（保留细雪减速修饰符避免闪烁）。
///
/// Immediately refreshes transient attribute modifiers after an effect change
/// and clamps health to the updated `MAX_HEALTH` and absorption to `MAX_ABSORPTION`.
fn refresh_player_limits(player: &mut Player) {
    let keep_frost = player
        .attributes
        .get(mc_bamboo_data::registries::attribute::MOVEMENT_SPEED)
        .and_then(|entry| entry.modifier("minecraft:powder_snow"))
        .is_some();
    crate::player_attributes::rebuild_player(player, keep_frost);
    let max = max_health(player);
    player.health.health = player.health.health.min(max);
    player.health.absorption = player.health.absorption.min(max_absorption(player));
}

/// `LivingEntity.getMaxAbsorption()`：吸收效果的修饰符每级加 4，没有效果就是 0。
///
/// `LivingEntity.getMaxAbsorption()`: the absorption effect's modifier adds 4 per level; without
/// the effect it is 0.
pub(crate) fn max_absorption(player: &Player) -> f32 {
    player
        .attributes
        .value(mc_bamboo_data::registries::attribute::MAX_ABSORPTION) as f32
}

/// `AbsorptionMobEffect.onEffectStarted`：属性修饰符挂上之后
/// `setAbsorptionAmount(max(现有, 4 * (等级 + 1)))`，夹到上限。
///
/// `AbsorptionMobEffect.onEffectStarted`: once the attribute modifiers are in,
/// `setAbsorptionAmount(max(current, 4 * (amplifier + 1)))`, clamped to the maximum.
fn start_absorption(player: &mut Player, amount: f32) {
    let max = max_absorption(player);
    player.health.absorption = player.health.absorption.max(amount).min(max);
}

/// 按效果表夹住血量 / 吸收的上限（`onEffect*` 的 `refreshDirtyAttributes`）。
/// `LivingEntity.onAttributeUpdated`：生命提升消失时血量随最大血量降下来，吸收效果消失
/// （到期、喝奶、`/effect clear`）时吸收血量随 `MAX_ABSORPTION` 清零。
///
/// Clamps health and absorption after the effect table changes
/// (`LivingEntity.onAttributeUpdated`): losing the absorption effect zeroes the hearts.
pub(crate) fn refresh_limits(region: &mut Region, id: PlayerId) {
    if let Some(player) = region.players.get_mut(&id) {
        refresh_player_limits(player);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::registries::mob_effect;
    use mc_bamboo_protocol::packet::play::{ClientInformation, GameMode};
    use uuid::Uuid;

    fn region_with_player() -> (Region, PlayerId) {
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
        // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
        // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
        player.motion.mark_loaded();
        region.insert_player(player);
        (region, id)
    }

    fn effects_changed(region: &mut Region) -> usize {
        let count = region
            .pending_triggers
            .iter()
            .filter(|event| event.trigger == "minecraft:effects_changed")
            .count();
        region.pending_triggers.clear();
        count
    }

    /// `ServerPlayer` 在 `onEffectAdded` / `onEffectUpdated` / `onEffectsRemoved` 里各触发一次
    /// `EFFECTS_CHANGED`：加上一次、到期一次、`/effect clear` 清掉东西一次、什么都没清不触发。
    ///
    /// `ServerPlayer` fires `EFFECTS_CHANGED` once in each of `onEffectAdded`,
    /// `onEffectUpdated` and `onEffectsRemoved`: once on adding, once on expiry, once when a
    /// clear removes something, and not when nothing was removed.
    #[test]
    fn adding_expiring_and_clearing_effects_fire_effects_changed() {
        let (mut region, id) = region_with_player();
        region.pending_triggers.clear();
        give(
            &mut region,
            id,
            EffectInstance::with_amplifier(mob_effect::SPEED, 1, 0),
        );
        assert_eq!(effects_changed(&mut region), 1);
        tick(&mut region);
        assert!(!region.players[&id].effects.has(mob_effect::SPEED));
        assert_eq!(effects_changed(&mut region), 1);
        assert!(!clear(&mut region, id, None));
        assert_eq!(effects_changed(&mut region), 0);
        give(
            &mut region,
            id,
            EffectInstance::with_amplifier(mob_effect::HASTE, 100, 0),
        );
        effects_changed(&mut region);
        assert!(clear(&mut region, id, None));
        assert_eq!(effects_changed(&mut region), 1);
    }

    /// `Axolotl.applySupportingEffects`：再生没有或 2399 刻内结束时换成
    /// `min(2400, 100 + 剩余)` 刻的再生 I，更长的不动；挖掘疲劳总是移除。
    ///
    /// `Axolotl.applySupportingEffects`: regeneration that is absent or ends within 2399
    /// ticks becomes `min(2400, 100 + remaining)` ticks of Regeneration I, longer ones stay;
    /// mining fatigue is always removed.
    #[test]
    fn axolotl_support_extends_regeneration_and_clears_mining_fatigue() {
        for (before, after) in [
            (None, 100),
            (Some(50), 150),
            (Some(2399), 2400),
            (Some(3000), 3000),
        ] {
            let (mut region, id) = region_with_player();
            if let Some(duration) = before {
                give(
                    &mut region,
                    id,
                    EffectInstance::new(mob_effect::REGENERATION, duration),
                );
            }
            give(
                &mut region,
                id,
                EffectInstance::new(mob_effect::MINING_FATIGUE, 600),
            );
            crate::interaction::send_effects(
                &mut region,
                None,
                &[mc_bamboo_blocks::Effect::AxolotlSupport {
                    player: id.0,
                    axolotl: mc_bamboo_blocks::entity::mob::effects::EffectSource {
                        uid: 7,
                        kind: mc_bamboo_data::registries::entity_type::AXOLOTL,
                        owner: None,
                    },
                }],
            );
            let player = &region.players[&id];
            assert_eq!(
                player
                    .effects
                    .get(mob_effect::REGENERATION)
                    .map(|instance| (instance.duration, instance.amplifier)),
                Some((after, 0)),
                "regeneration before: {before:?}"
            );
            assert!(!player.effects.has(mob_effect::MINING_FATIGUE));
        }
    }

    #[test]
    fn instant_effects_apply_at_once() {
        let (mut region, id) = region_with_player();
        give(
            &mut region,
            id,
            EffectInstance::with_amplifier(mob_effect::SPEED, 100, 0),
        );
        let hp = region.players[&id].health.health;
        apply_instantaneous(&mut region, id, mob_effect::INSTANT_DAMAGE, 0);
        assert_eq!(region.players[&id].health.health, hp - 6.0);
        // 瞬间效果不进表，原来的效果还在。
        assert_eq!(region.players[&id].effects.len(), 1);
        assert!(region.players[&id].effects.has(mob_effect::SPEED));
    }

    /// `LivingEntity.addEffect` 每次都 `onEffectStarted`：吸收还没到期时再吃一个金苹果，
    /// `AbsorptionMobEffect.onEffectStarted` 把被打掉的黄心补回 `4 * (等级 + 1)`，多出来的留着。
    ///
    /// `LivingEntity.addEffect` always runs `onEffectStarted`: a second golden apple while the
    /// first still lasts refills the absorption lost so far to `4 * (amplifier + 1)`
    /// (`AbsorptionMobEffect.onEffectStarted`), and keeps anything above that.
    #[test]
    fn absorption_is_refilled_by_another_golden_apple() {
        let (mut region, id) = region_with_player();
        let apple =
            |amplifier| EffectInstance::with_amplifier(mob_effect::ABSORPTION, 2400, amplifier);
        give(&mut region, id, apple(0));
        assert_eq!(region.players[&id].health.absorption, 4.0);
        region.players.get_mut(&id).unwrap().health.absorption = 1.0;
        give(&mut region, id, apple(0));
        assert_eq!(region.players[&id].health.absorption, 4.0);
        // 附魔金苹果是吸收 IV。 / An enchanted golden apple is Absorption IV.
        give(&mut region, id, apple(3));
        assert_eq!(region.players[&id].health.absorption, 16.0);
        give(&mut region, id, apple(0));
        assert_eq!(region.players[&id].health.absorption, 16.0);
    }

    /// `LivingEntity.onAttributeUpdated` 把吸收血量夹到 `MAX_ABSORPTION`：效果到期或被清掉时
    /// 修饰符没了，上限是 0，黄心跟着消失。
    ///
    /// `LivingEntity.onAttributeUpdated` clamps absorption to `MAX_ABSORPTION`: when the effect
    /// expires or is cleared its modifier goes, the maximum is 0 and the hearts disappear.
    #[test]
    fn absorption_hearts_end_with_the_effect() {
        for clear_it in [false, true] {
            let (mut region, id) = region_with_player();
            give(
                &mut region,
                id,
                EffectInstance::with_amplifier(mob_effect::ABSORPTION, 2, 1),
            );
            assert_eq!(region.players[&id].health.absorption, 8.0);
            if clear_it {
                assert!(clear(&mut region, id, None));
            } else {
                tick(&mut region);
                assert_eq!(region.players[&id].health.absorption, 8.0);
                tick(&mut region);
            }
            assert!(!region.players[&id].effects.has(mob_effect::ABSORPTION));
            assert_eq!(region.players[&id].health.absorption, 0.0);
        }
    }
}
