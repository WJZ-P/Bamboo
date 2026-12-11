//! 玩家的不死图腾：`LivingEntity.checkTotemDeathProtection` 的玩家一支。
//!
//! 受伤链路判定血量归零之后、`die` 之前调 [`check`]：`#bypasses_invulnerability`
//! 的伤害救不了；先主手后副手找带 `death_protection` 的物品，扣一个，`ServerPlayer`
//! 记 `ITEM_USED`、触发 `used_totem`，血量设成 1，按组件跑死亡效果（不死图腾清空效果，
//! 再挂再生 / 伤害吸收 / 抗火），最后广播 35 号实体事件。
//!
//! The player branch of `LivingEntity.checkTotemDeathProtection`, called by the hurt
//! path once health reaches zero and before `die`.

use mc_bamboo_blocks::{entity::mob::DamageSource, shield};
use mc_bamboo_core::Hand;
use mc_bamboo_protocol::{
    components::value::ConsumeEffect, item::ItemStack, packet::play::EntityEvent,
};

use crate::{
    inbound::PlayerId,
    player_hurt::HurtParts,
    stats::{Stat, StatKind},
};

/// `checkTotemDeathProtection`：救下来返回真。`random` 是受伤链路正在用的玩家实体
/// 随机源副本（有的话），`ApplyStatusEffectsConsumeEffect` 从它取数。
///
/// `checkTotemDeathProtection`: true when the player is saved. `random` is the hurt
/// path's copy of the player's entity random, if any; `ApplyStatusEffectsConsumeEffect`
/// draws from it.
pub(crate) fn check(
    parts: &mut HurtParts<'_>,
    id: PlayerId,
    source: &DamageSource,
    random: &mut Option<mc_bamboo_blocks::entity::JavaRandom>,
) -> bool {
    if source.kind.bypasses_invulnerability() {
        return false;
    }
    let Some(player) = parts.players.get_mut(&id) else {
        return false;
    };
    let mut found = None;
    for hand in [Hand::Main, Hand::Off] {
        let slot = player.inventory.hand_slot(hand);
        if let Some(effects) = shield::death_protection(&player.inventory.slots[slot]) {
            // 官方先 `copy()` 再 `shrink(1)`：统计、进度和游戏事件用的都是扣之前的那一份。
            // Vanilla copies before `shrink(1)`: the stat, the trigger and the game event all
            // use the copy from before.
            let used = player.inventory.slots[slot].clone();
            let held = &mut player.inventory.slots[slot];
            held.count -= 1;
            if held.count <= 0 {
                *held = ItemStack::empty();
            }
            found = Some((slot, used, effects));
            break;
        }
    }
    let Some((slot, used, effects)) = found else {
        return false;
    };
    // `ServerPlayer`：`ITEM_USED`、`USED_TOTEM`，再对扣之前的那一份
    // `causeUseVibration(ITEM_INTERACT_FINISH)`（`use_effects` 允许振动才发，玩家脚下）。
    // `ServerPlayer`: `ITEM_USED`, `USED_TOTEM`, then
    // `causeUseVibration(ITEM_INTERACT_FINISH)` on the copy from before (only when its
    // `use_effects` allow vibrations), at the player's feet.
    player
        .item_use_stats
        .award(Stat::new(StatKind::Used, used.item), 1);
    let position = player.position();
    let name = mc_bamboo_data::items::ITEMS
        .get(used.item as usize)
        .map_or("minecraft:air", |item| item.name);
    if let Some(events) = parts.pending_triggers.as_deref_mut() {
        events.push(crate::advancement_triggers::PendingEvent {
            player: id,
            trigger: "minecraft:used_totem",
            payload: serde_json::json!({"item": name}),
        });
    }
    if parts.has_game_event_observers && mc_bamboo_blocks::world::use_vibrations(&used) {
        let context = parts.player_event_context(id);
        parts.emit_game_event(
            mc_bamboo_blocks::game_event::GameEvent::ItemInteractFinish,
            position,
            context,
        );
    }
    // `setHealth(1)`：夹到 `[0, 最大生命]`。
    // `setHealth(1)`: clamped to `[0, max health]`.
    if let Some(player) = parts.players.get_mut(&id) {
        let max = crate::player_effects::max_health(player);
        player.health.health = mc_bamboo_core::mth::clamp_f32(1.0, 0.0, max);
        player.sync.metadata_dirty = true;
    }
    // `DeathProtection.applyEffects`：玩家随机源先和受伤链路的副本对齐，跑完再写回。
    // `DeathProtection.applyEffects`: align the player random with the hurt path's copy
    // first and write it back afterwards.
    if let (Some(state), Some(player)) = (random.as_ref(), parts.players.get_mut(&id)) {
        player.random = *state;
    }
    for effect in &effects {
        apply_effect(parts, id, effect);
    }
    if let (Some(state), Some(player)) = (random.as_mut(), parts.players.get(&id)) {
        *state = player.random;
    }
    let frames = crate::links::encode_frames(&EntityEvent {
        entity_id: id.0,
        event: 35,
    });
    crate::player_hurt::send_to_tracking_and_self(parts, id, &frames);
    if let Some(player) = parts.players.get_mut(&id) {
        crate::inventory::send_slot(player, parts.links, slot);
    }
    true
}

/// `ConsumeEffect.apply` 落到玩家身上（不借整张 `Region`）：清空效果、按概率挂效果。
/// `ApplyStatusEffectsConsumeEffect` 不管概率多少都先取一次实体随机数。
///
/// `ConsumeEffect.apply` on a player without the whole `Region`: clearing and
/// probabilistic effects. `ApplyStatusEffectsConsumeEffect` always draws one entity
/// random first, whatever the probability.
fn apply_effect(parts: &mut HurtParts<'_>, id: PlayerId, effect: &ConsumeEffect) {
    match effect {
        ConsumeEffect::ClearAllEffects => {
            if crate::player_effects::clear_in(parts.players, parts.links, id, None)
                && let Some(events) = parts.pending_triggers.as_deref_mut()
            {
                events.push(effects_changed(id));
            }
        }
        ConsumeEffect::ApplyEffects {
            effects,
            probability,
        } => {
            let Some(roll) = parts
                .players
                .get_mut(&id)
                .map(|player| player.random.next_float())
            else {
                return;
            };
            if roll >= *probability {
                return;
            }
            for instance in effects {
                let mut added = mc_bamboo_blocks::entity::mob::effects::EffectInstance::with_flags(
                    instance.effect,
                    instance.details.duration,
                    instance.details.amplifier,
                    instance.details.ambient,
                    instance.details.show_particles,
                );
                added.show_icon = instance.details.show_icon;
                if crate::player_effects::give_in(parts.players, parts.links, id, added)
                    && let Some(events) = parts.pending_triggers.as_deref_mut()
                {
                    events.push(effects_changed(id));
                }
            }
        }
        // `RemoveStatusEffectsConsumeEffect`：集合里每个效果各 `removeEffect` 一次。
        // `RemoveStatusEffectsConsumeEffect`: `removeEffect` for each effect in the set.
        ConsumeEffect::RemoveEffects { effects } => {
            for effect in crate::player_effects::holder_set_effects(effects) {
                if crate::player_effects::clear_in(parts.players, parts.links, id, Some(effect))
                    && let Some(events) = parts.pending_triggers.as_deref_mut()
                {
                    events.push(effects_changed(id));
                }
            }
        }
        // 自定义 `death_protection` 里的放音效和随机传送：受伤链路拿不到声音种子源和区块，
        // 原版图腾也不用，这里不做。
        // Sounds and random teleports in a custom `death_protection`: the hurt path has no
        // sound seed source or chunks, and the vanilla totem uses neither, so they are skipped.
        ConsumeEffect::PlaySound { .. } | ConsumeEffect::TeleportRandomly { .. } => {}
    }
}

/// 官方 `EffectsChangedTrigger.trigger(ServerPlayer)`。
fn effects_changed(id: PlayerId) -> crate::advancement_triggers::PendingEvent {
    crate::advancement_triggers::PendingEvent {
        player: id,
        trigger: "minecraft:effects_changed",
        payload: serde_json::json!({"effects": {}}),
    }
}

#[cfg(test)]
mod tests {
    use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::{items, registries::mob_effect};
    use mc_bamboo_protocol::{
        item::ItemStack,
        packet::play::{ClientInformation, GameMode},
    };
    use uuid::Uuid;

    use crate::{inbound::PlayerId, player::Player, region::Region};

    fn region_with(health: f32, slot: usize, held: ItemStack) -> (Region, PlayerId) {
        let mut region = Region::new(2, 20, false);
        region.global.difficulty = crate::world_state::Difficulty::Normal;
        let id = PlayerId(1);
        let mut player = Player::new(
            id,
            Uuid::nil(),
            "Test".to_owned(),
            GameMode::Survival,
            ClientInformation::default(),
            Vec3::new(0.5, 64.0, 0.5),
        );
        player.health.health = health;
        player.inventory.slots[slot] = held;
        // 夹具当客户端已经加载完（`player_loaded`），否则 `isInvulnerableTo` 挡掉所有伤害。
        // The fixture's client has loaded (`player_loaded`); otherwise every hit is blocked.
        player.motion.mark_loaded();
        region.insert_player(player);
        (region, id)
    }

    fn zombie_hit() -> DamageSource {
        let mut source =
            DamageSource::environment(DamageKind::MobAttack).with_non_player_cause(true);
        source.attacker = Some(1 << 20);
        source.direct = Some(1 << 20);
        source.position = Some(Vec3::new(1.5, 64.0, 0.5));
        source
    }

    fn hit(region: &mut Region, id: PlayerId, source: DamageSource, amount: f32) -> bool {
        let (mut level, ticks) = region.entity_level();
        let mut world = mc_bamboo_blocks::World::new(&mut level, ticks);
        world.hurt_player_from_mob(id.0, source, amount, None)
    }

    #[test]
    fn a_totem_in_the_off_hand_saves_the_player() {
        let (mut region, id) = region_with(
            2.0,
            crate::inventory::OFF_HAND,
            ItemStack::new(items::TOTEM_OF_UNDYING, 1),
        );
        let before = region.players[&id].random;
        assert!(hit(&mut region, id, zombie_hit(), 5.0));
        let player = &region.players[&id];
        assert!(!player.dead);
        assert_eq!(player.health.health, 1.0);
        assert!(player.inventory.slots[crate::inventory::OFF_HAND].is_empty());
        assert!(player.effects.has(mob_effect::REGENERATION));
        assert!(player.effects.has(mob_effect::ABSORPTION));
        assert!(player.effects.has(mob_effect::FIRE_RESISTANCE));
        // 伤害吸收 II：`4 * (1 + 1)`。
        assert_eq!(player.health.absorption, 8.0);
        assert_eq!(player.item_use_stats.item_used(items::TOTEM_OF_UNDYING), 1);
        // 唯一一条 `apply_effects`（三个效果）取一次玩家随机数（概率 1 也取）。
        let mut expected = before;
        expected.next_float();
        assert_eq!(player.random, expected);
    }

    /// 自定义 `death_protection` 里的 `remove_effects`：照 `RemoveStatusEffectsConsumeEffect`
    /// 只去掉列出的效果，去掉了就记一次 `effects_changed`。
    ///
    /// A custom `death_protection` with `remove_effects`: per
    /// `RemoveStatusEffectsConsumeEffect` only the listed effect goes, and a removal records
    /// `effects_changed`.
    #[test]
    fn a_custom_death_protection_removes_the_listed_effects() {
        use mc_bamboo_blocks::entity::mob::effects::EffectInstance;
        use mc_bamboo_data::registries::data_component_type as kinds;
        use mc_bamboo_protocol::components::{
            ComponentPatch, ComponentValue, PatchEntry, cursor::HolderSet, value::ConsumeEffect,
        };
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::DEATH_PROTECTION,
            PatchEntry::Set(ComponentValue::DeathProtection(vec![
                ConsumeEffect::RemoveEffects {
                    effects: HolderSet::Ids(vec![mob_effect::POISON]),
                },
            ])),
        );
        let (added, removed) = patch.to_opaque();
        let charm = ItemStack {
            added,
            removed,
            ..ItemStack::new(items::STICK, 1)
        };
        let (mut region, id) = region_with(2.0, crate::inventory::OFF_HAND, charm);
        for effect in [mob_effect::POISON, mob_effect::SPEED] {
            crate::player_effects::give(&mut region, id, EffectInstance::new(effect, 200));
        }
        region.pending_triggers.clear();
        assert!(hit(&mut region, id, zombie_hit(), 5.0));
        let player = &region.players[&id];
        assert!(!player.dead);
        assert!(!player.effects.has(mob_effect::POISON));
        assert!(player.effects.has(mob_effect::SPEED));
        assert!(
            region
                .pending_triggers
                .iter()
                .any(|event| event.trigger == "minecraft:effects_changed")
        );
    }

    #[test]
    fn the_void_ignores_the_totem() {
        let (mut region, id) = region_with(
            2.0,
            crate::inventory::OFF_HAND,
            ItemStack::new(items::TOTEM_OF_UNDYING, 1),
        );
        assert!(hit(
            &mut region,
            id,
            DamageSource::environment(DamageKind::OutOfWorld),
            5.0
        ));
        let player = &region.players[&id];
        assert!(player.dead);
    }
}
