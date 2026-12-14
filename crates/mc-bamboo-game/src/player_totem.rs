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

/// 从第一次随机传送开始，原列表剩下的效果和图腾动画一起等到能读区块时再执行。
/// Resume the original list at its first teleport once chunks are accessible, then send the animation.
#[derive(Debug, PartialEq)]
pub(crate) struct PendingTeleport {
    id: PlayerId,
    /// 用掉的图腾格；插件放行、没拿图腾时是 `None`。 / The used slot; `None` without a totem.
    slot: Option<usize>,
    effects: Vec<ConsumeEffect>,
}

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
    let found = [Hand::Main, Hand::Off].into_iter().find_map(|hand| {
        let slot = player.inventory.hand_slot(hand);
        let held = &player.inventory.slots[slot];
        shield::death_protection(held).map(|effects| (slot, (hand, held.item), effects))
    });
    if parts
        .entities
        .hooks
        .rejects_resurrection(|| player.entity_subject(), found.as_ref().map(|f| f.1))
    {
        return false;
    }
    let (used_slot, mut effects) = if let Some((slot, _, effects)) = found {
        // 官方先 `copy()` 再 `shrink(1)`：统计、进度和游戏事件用的都是扣之前的那一份。
        // Vanilla copies before `shrink(1)`: the stat, the trigger and the game event all
        // use the copy from before.
        let used = player.inventory.slots[slot].clone();
        let held = &mut player.inventory.slots[slot];
        held.count -= 1;
        if held.count <= 0 {
            *held = ItemStack::empty();
        }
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
        (Some(slot), effects)
    } else if let Some(effects) = shield::default_death_protection() {
        (None, effects)
    } else {
        return false;
    };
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
    for (index, effect) in effects.iter().enumerate() {
        if matches!(effect, ConsumeEffect::TeleportRandomly { .. })
            && let Some(queue) = parts.totem_teleports.as_deref_mut()
        {
            if let (Some(state), Some(player)) = (random.as_mut(), parts.players.get(&id)) {
                *state = player.random;
            }
            effects.drain(..index);
            queue.push(PendingTeleport {
                id,
                slot: used_slot,
                effects,
            });
            return true;
        }
        apply_effect(parts, id, effect);
    }
    if let (Some(state), Some(player)) = (random.as_mut(), parts.players.get(&id)) {
        *state = player.random;
    }
    finish(parts, id, used_slot);
    true
}

fn finish(parts: &mut HurtParts<'_>, id: PlayerId, used_slot: Option<usize>) {
    let frames = crate::links::encode_frames(&EntityEvent {
        entity_id: id.0,
        event: 35,
    });
    crate::player_hurt::send_to_tracking_and_self(parts, id, &frames);
    if let Some(slot) = used_slot
        && let Some(player) = parts.players.get_mut(&id)
    {
        crate::inventory::send_slot(player, parts.links, slot);
    }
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
            if crate::player_effects::clear_in(
                &parts.entities.hooks,
                parts.players,
                parts.links,
                id,
                None,
            ) && let Some(events) = parts.pending_triggers.as_deref_mut()
            {
                events.push(effects_changed(parts.players, id));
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
                if crate::player_effects::give_in(
                    &parts.entities.hooks,
                    parts.players,
                    parts.links,
                    id,
                    added,
                ) && let Some(events) = parts.pending_triggers.as_deref_mut()
                {
                    events.push(effects_changed(parts.players, id));
                }
            }
        }
        // `RemoveStatusEffectsConsumeEffect`：集合里每个效果各 `removeEffect` 一次。
        // `RemoveStatusEffectsConsumeEffect`: `removeEffect` for each effect in the set.
        ConsumeEffect::RemoveEffects { effects } => {
            for effect in crate::player_effects::holder_set_effects(effects) {
                if crate::player_effects::clear_in(
                    &parts.entities.hooks,
                    parts.players,
                    parts.links,
                    id,
                    Some(effect),
                ) && let Some(events) = parts.pending_triggers.as_deref_mut()
                {
                    events.push(effects_changed(parts.players, id));
                }
            }
        }
        ConsumeEffect::PlaySound { sound } => {
            crate::player_consume::play_consume_sound(
                parts.players,
                parts.links,
                parts.sound_seeds,
                id,
                sound,
            );
        }
        // 需要区块的效果由 land_teleports 执行。
        // Effects requiring chunks run in land_teleports.
        ConsumeEffect::TeleportRandomly { .. } => {}
    }
}

/// 落地排队的图腾随机传送（[`crate::region::Region::pending_totem_teleports`]）。
/// `random` 是受伤链路给这名玩家用的随机源副本时，先把它放回玩家身上再传送、传送后写回副本，
/// 调用方事后照常把副本写回玩家。
///
/// Land the queued totem random teleports
/// ([`crate::region::Region::pending_totem_teleports`]). When `random` is the hurt path's
/// copy of this player's random, put it on the player before teleporting and write it back
/// to the copy afterwards; the caller writes the copy back to the player as usual.
pub(crate) fn land_teleports(
    region: &mut crate::region::Region,
    mut random: Option<(PlayerId, &mut Option<mc_bamboo_blocks::entity::JavaRandom>)>,
) {
    if region.pending_totem_teleports.is_empty() {
        return;
    }
    for PendingTeleport { id, slot, effects } in std::mem::take(&mut region.pending_totem_teleports)
    {
        let copy = random
            .as_mut()
            .filter(|(owner, _)| *owner == id)
            .and_then(|(_, copy)| copy.as_mut());
        if let (Some(state), Some(player)) = (copy.as_deref(), region.players.get_mut(&id)) {
            player.random = *state;
        }
        for effect in &effects {
            if let ConsumeEffect::TeleportRandomly {
                diameter,
                directional_particles,
            } = effect
            {
                crate::player_consume::teleport_randomly(
                    region,
                    id,
                    *diameter,
                    *directional_particles,
                );
            } else {
                apply_effect(&mut region.hurt_parts(), id, effect);
            }
        }
        finish(&mut region.hurt_parts(), id, slot);
        if let (Some(state), Some(player)) = (copy, region.players.get(&id)) {
            *state = player.random;
        }
    }
}

/// 官方 `EffectsChangedTrigger.trigger(ServerPlayer, null)`：带玩家此刻的全部效果。
///
/// Vanilla `EffectsChangedTrigger.trigger(ServerPlayer, null)`, with all the player's effects
/// now.
fn effects_changed(
    players: &std::collections::BTreeMap<PlayerId, crate::player::Player>,
    id: PlayerId,
) -> crate::advancement_triggers::PendingEvent {
    crate::advancement_triggers::PendingEvent {
        player: id,
        trigger: "minecraft:effects_changed",
        payload: players.get(&id).map_or_else(
            || serde_json::json!({"effects": []}),
            crate::player_effects::effects_payload,
        ),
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

    /// 带 `death_protection` 消耗效果列表的木棍。
    ///
    /// A stick carrying a `death_protection` consume effect list.
    fn charm(effects: Vec<mc_bamboo_protocol::components::value::ConsumeEffect>) -> ItemStack {
        use mc_bamboo_data::registries::data_component_type as kinds;
        use mc_bamboo_protocol::components::{ComponentPatch, ComponentValue, PatchEntry};
        let mut patch = ComponentPatch::new();
        patch.put(
            kinds::DEATH_PROTECTION,
            PatchEntry::Set(ComponentValue::DeathProtection(effects)),
        );
        let (added, removed) = patch.to_opaque();
        ItemStack {
            added,
            removed,
            ..ItemStack::new(items::STICK, 1)
        }
    }

    /// 平地上的一名玩家，脚下一片石头，玩家随机源固定成 42。
    ///
    /// A player on flat ground with stone underfoot and the player random seeded with 42.
    fn on_floor(held: ItemStack) -> (Region, PlayerId) {
        let (mut region, id) = region_with(2.0, crate::inventory::OFF_HAND, held);
        region.use_infinite_flat_chunks();
        for x in -10..=10 {
            for z in -10..=10 {
                region.chunks.set_block(
                    mc_bamboo_core::BlockPos::new(x, 63, z),
                    mc_bamboo_data::blocks::STONE,
                );
            }
        }
        crate::player_move::place_player(&mut region, id, Vec3::new(0.5, 64.0, 0.5));
        region.players.get_mut(&id).unwrap().random = mc_bamboo_blocks::entity::JavaRandom::new(42);
        (region, id)
    }

    /// 自定义 `death_protection` 的 `play_sound`：在玩家方块中心放内联音效，种子从
    /// `soundSeedGenerator` 取，本人也收到。
    ///
    /// A custom `death_protection` `play_sound`: the inline sound at the centre of the
    /// player's block, seeded from `soundSeedGenerator`, heard by the player too.
    #[test]
    fn a_custom_death_protection_plays_its_sound() {
        use mc_bamboo_protocol::{
            codec::Reader,
            components::{cursor::Holder, value::ConsumeEffect, value::SoundEvent},
        };
        let (mut region, id) = on_floor(charm(vec![ConsumeEffect::PlaySound {
            sound: Holder::Inline(SoundEvent {
                location: "custom:saved".to_owned(),
                fixed_range: Some(8.0),
            }),
        }]));
        crate::player_move::place_player(&mut region, id, Vec3::new(3.25, 64.0, -1.75));
        let sink = crate::command::test_support::Sink::default();
        region.links.add(id, Box::new(sink.clone()));
        sink.take_frames();
        assert!(hit(&mut region, id, zombie_hit(), 5.0));
        assert!(!region.players[&id].dead);
        region.links.flush();
        let sounds: Vec<_> = sink
            .take_frames()
            .into_iter()
            .filter(|(packet, _)| *packet == mc_bamboo_data::packets::play::clientbound::SOUND)
            .filter_map(|(_, body)| {
                let mut reader = Reader::new(&body);
                // 内联音效：先写 0，再写标识符和可选的固定范围。
                // An inline sound: 0, then the identifier and the optional fixed range.
                (reader.varint().ok()? == 0).then_some(())?;
                let location = reader.string(32767).ok()?.to_owned();
                let range = reader.bool().ok()?.then(|| reader.f32().ok()).flatten();
                let source = reader.varint().ok()?;
                let xyz = [reader.i32().ok()?, reader.i32().ok()?, reader.i32().ok()?];
                Some((location, range, source, xyz))
            })
            .collect();
        assert_eq!(
            sounds,
            vec![(
                "custom:saved".to_owned(),
                Some(8.0),
                i32::from(mc_bamboo_data::sounds::PLAYERS.id()),
                [28, 516, -12]
            )]
        );
    }

    /// 自定义 `death_protection` 的 `teleport_randomly`：生物在实体刻里打死玩家时排进区域队列，
    /// 借用交回后（`send_effects`）落地；第一次就落在石头上，玩家随机源正好走了三步。
    ///
    /// A custom `death_protection` `teleport_randomly`: a mob killing the player in the entity
    /// tick queues it on the region, landing once the borrow is back (`send_effects`); the
    /// first try lands on the stone, and the player random moved exactly three steps.
    #[test]
    fn a_custom_death_protection_teleports_after_a_mob_hit() {
        use mc_bamboo_protocol::components::value::ConsumeEffect;
        let (mut region, id) = on_floor(charm(vec![ConsumeEffect::TeleportRandomly {
            diameter: 16.0,
            directional_particles: false,
        }]));
        assert!(hit(&mut region, id, zombie_hit(), 5.0));
        assert_eq!(
            region.pending_totem_teleports,
            vec![super::PendingTeleport {
                id,
                slot: Some(crate::inventory::OFF_HAND),
                effects: vec![ConsumeEffect::TeleportRandomly {
                    diameter: 16.0,
                    directional_particles: false
                }],
            }]
        );
        crate::interaction::send_effects(&mut region, None, &[]);
        assert!(region.pending_totem_teleports.is_empty());
        let player = &region.players[&id];
        assert!(!player.dead);
        let facts = mc_bamboo_data::dimension::DimensionFacts::of(region.dim);
        let mut expected = mc_bamboo_blocks::entity::JavaRandom::new(42);
        let wanted = mc_bamboo_blocks::entity::mob::random_teleport::consume_attempt(
            Vec3::new(0.5, 64.0, 0.5),
            16.0,
            facts.min_y,
            facts.logical_height,
            &mut || expected.next_double(),
        );
        let landed = player.position();
        assert_eq!((landed.x, landed.z), (wanted.x, wanted.z));
        assert!((64.0..65.0).contains(&landed.y), "{landed:?}");
        assert_eq!(player.random.state(), expected.state());
    }

    #[test]
    fn custom_death_protection_rolls_after_teleport_and_then_broadcasts_35() {
        use mc_bamboo_data::packets::play::clientbound;
        use mc_bamboo_protocol::components::value::{
            ConsumeEffect, EffectDetails, MobEffectInstance,
        };
        let (mut region, id) = on_floor(charm(vec![
            ConsumeEffect::TeleportRandomly {
                diameter: 16.0,
                directional_particles: false,
            },
            ConsumeEffect::ApplyEffects {
                probability: 0.5,
                effects: vec![MobEffectInstance {
                    effect: mob_effect::REGENERATION,
                    details: EffectDetails {
                        amplifier: 0,
                        duration: 60,
                        ambient: false,
                        show_particles: true,
                        show_icon: true,
                        hidden_effect: None,
                    },
                }],
            },
        ]));
        let sink = crate::command::test_support::Sink::default();
        region.links.add(id, Box::new(sink.clone()));
        sink.take_frames();
        let mut expected = mc_bamboo_blocks::entity::JavaRandom::new(42);
        let x = 0.5 + (expected.next_double() - 0.5) * 16.0;
        expected.next_double();
        let z = 0.5 + (expected.next_double() - 0.5) * 16.0;
        let applied = expected.next_float() < 0.5;
        assert!(hit(&mut region, id, zombie_hit(), 5.0));
        crate::interaction::send_effects(&mut region, None, &[]);
        let player = &region.players[&id];
        assert_eq!((player.position().x, player.position().z), (x, z));
        assert_eq!(player.effects.has(mob_effect::REGENERATION), applied);
        assert_eq!(player.random.state(), expected.state());
        region.links.flush();
        let frames = sink.take_frames();
        let position = frames
            .iter()
            .position(|(packet, _)| *packet == clientbound::PLAYER_POSITION)
            .unwrap();
        let events = frames
            .iter()
            .enumerate()
            .filter_map(|(i, (packet, body))| {
                (*packet == clientbound::ENTITY_EVENT && body.last() == Some(&35)).then_some(i)
            })
            .collect::<Vec<_>>();
        assert_eq!(events.len(), 1);
        assert!(position < events[0]);
    }

    /// 命令打死（`/damage`、`/kill` 那条带随机源副本的路）：传送当场在受伤链路收尾时落地，
    /// 用的是副本，副本跟着走三步，调用方写回之后玩家随机源和传送取数一致。
    ///
    /// A command kill (the `/damage` and `/kill` path with a random copy): the teleport lands
    /// as the hurt path finishes, drawing from the copy, which moves three steps, so the
    /// player random matches the teleport draws once the caller writes it back.
    #[test]
    fn a_custom_death_protection_teleports_with_the_hurt_random_copy() {
        use mc_bamboo_protocol::components::value::ConsumeEffect;
        let (mut region, id) = on_floor(charm(vec![ConsumeEffect::TeleportRandomly {
            diameter: 16.0,
            directional_particles: true,
        }]));
        let mut random = Some(region.players[&id].random);
        // 受伤链路自己在副本上取过数（这里假装取了一次），落点要接着副本往下取。
        // The hurt path already drew from the copy (pretend once here); the landing continues
        // from the copy.
        random.as_mut().unwrap().next_float();
        assert!(crate::player_hurt::hurt_player(
            &mut region,
            id,
            DamageSource::environment(DamageKind::Generic),
            5.0,
            &mut random,
        ));
        assert!(region.pending_totem_teleports.is_empty());
        let mut expected = mc_bamboo_blocks::entity::JavaRandom::new(42);
        expected.next_float();
        let facts = mc_bamboo_data::dimension::DimensionFacts::of(region.dim);
        let wanted = mc_bamboo_blocks::entity::mob::random_teleport::consume_attempt(
            Vec3::new(0.5, 64.0, 0.5),
            16.0,
            facts.min_y,
            facts.logical_height,
            &mut || expected.next_double(),
        );
        let landed = region.players[&id].position();
        assert_eq!((landed.x, landed.z), (wanted.x, wanted.z));
        assert_eq!(random.map(|random| random.state()), Some(expected.state()));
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
