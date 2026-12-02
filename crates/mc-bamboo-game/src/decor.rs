//! 交互实体和坐垫在游戏层的那一半：玩家右键（`Interaction.interact` / `Cushion.interact`）、
//! 交互实体被左键时记下攻击者，以及两条进度触发器。
//!
//! The game-layer half of interactions and cushions: right clicks
//! (`Interaction.interact` / `Cushion.interact`), recording an interaction's
//! attacker, and the two advancement triggers.

use mc_bamboo_blocks::{
    InteractionResult, World,
    entity::{EntityKind, KindPublic, decor::PlayerAction},
};
use mc_bamboo_core::{Hand, Vec3};
use mc_bamboo_data::sounds;

use crate::{inbound::PlayerId, interaction, region::Region};

/// `Entity.playSound(sound, 1, 1)`：在实体的位置、`NEUTRAL` 声道、发给附近所有人（发起的玩家
/// 也听得到）。静音的实体由调用方先挡掉。
///
/// `Entity.playSound(sound, 1, 1)`: at the entity, on the `NEUTRAL` source, to
/// everyone nearby including the player who caused it. Silent entities are
/// filtered by the caller.
pub(crate) fn play_entity_sound(region: &mut Region, at: Vec3, name: &str) {
    let effects = {
        let (mut level, ticks) = region.block_level();
        let mut world = World::new(&mut level, ticks);
        world.play_sound(
            at,
            sounds::sound_event(name),
            sounds::NEUTRAL,
            1.0,
            1.0,
            false,
        );
        world.into_effects()
    };
    interaction::send_effects(region, None, &effects);
}

/// 玩家对交互实体或坐垫的右键：返回 `None` 表示不是这两种实体，交给调用方的其它分支。
///
/// A player's right click on an interaction or cushion; `None` when the target
/// is neither, leaving it to the caller's other branches.
pub(crate) fn interact(
    region: &mut Region,
    id: PlayerId,
    entity_id: i32,
    hand: Hand,
    sneaking: bool,
    held_name: &str,
) -> Option<InteractionResult> {
    /// 右键的是哪一种。
    enum Target {
        Interaction,
        Cushion {
            occupied: bool,
            silent: bool,
            at: Vec3,
        },
    }
    let public = region.entities.public_at(entity_id)?;
    let target = match &public.kind {
        KindPublic::Decor(data) if data.interaction().is_some() => Target::Interaction,
        KindPublic::Cushion(cushion) => Target::Cushion {
            occupied: !cushion.passengers.is_empty(),
            silent: cushion.base.silent,
            at: public.position,
        },
        _ => return None,
    };
    let result = match target {
        Target::Interaction => {
            // `Interaction.interact`：服务端记下这名玩家和这一刻，返回 `CONSUME`（不挥手）。
            // `Interaction.interact`: record the player and the time; `CONSUME`
            // (no swing).
            let uuid = *region.players.get(&id)?.uuid.as_bytes();
            let now = region.tick.game_time();
            region.entities.with_mut(entity_id, |entity| {
                if let Some(data) = entity.decor_mut()
                    && let mc_bamboo_blocks::entity::decor::DecorKind::Interaction(interaction) =
                        &mut data.kind
                {
                    interaction.interaction = Some(PlayerAction {
                        player: uuid,
                        timestamp: now,
                    });
                }
            });
            InteractionResult::Consume
        }
        Target::Cushion {
            occupied,
            silent,
            at,
        } => {
            // `Cushion.interact`：潜行或已经有人坐着就 `PASS`；坐上去了 `SUCCESS_SERVER`
            // 并播坐下的音效，没坐上 `CONSUME`。
            // `Cushion.interact`: sneaking or already occupied passes; sitting
            // down is `SUCCESS_SERVER` with the sit sound, otherwise `CONSUME`.
            if sneaking || occupied {
                return Some(InteractionResult::Pass);
            }
            crate::riding::mount(region, id, entity_id);
            if crate::riding::passengers(region, entity_id).contains(&id.0) {
                if !silent {
                    play_entity_sound(region, at, "minecraft:entity.cushion.sit");
                }
                InteractionResult::SuccessServer
            } else {
                InteractionResult::Consume
            }
        }
    };
    // `handleInteract`：成功就报 `PLAYER_INTERACTED_WITH_ENTITY`，两种结果都是
    // `ItemContext.DEFAULT`（带交互前手里那件），再按 `shouldSwing` 挥手。
    // `handleInteract`: a success fires `PLAYER_INTERACTED_WITH_ENTITY` with the
    // stack held before (both results use `ItemContext.DEFAULT`), then swings per
    // `shouldSwing`.
    if result.consumes_action() {
        let payload = serde_json::json!({
            "item": held_name,
            "entity": crate::advancement_triggers::entity_descriptor(region, entity_id),
            "player": crate::advancement_triggers::player_descriptor(region, id),
        });
        crate::advancement_triggers::record(
            region,
            id,
            "minecraft:player_interacted_with_entity",
            payload,
        );
    }
    if result == InteractionResult::SuccessServer {
        crate::entity_sync::broadcast_swing_with_self(region, id, hand);
    }
    Some(result)
}

/// `Interaction.skipAttackInteraction` 的记录部分：记下攻击者和这一刻，触发
/// `PLAYER_HURT_ENTITY`（`generic` 伤害、造成和受到都是 1、没被挡）。返回 `response`。
///
/// The recording half of `Interaction.skipAttackInteraction`: store the attacker
/// and the time and fire `PLAYER_HURT_ENTITY` (generic damage, 1 dealt and
/// taken, not blocked). Returns `response`.
pub(crate) fn record_attack(region: &mut Region, id: PlayerId, entity_id: i32) -> bool {
    let Some(uuid) = region
        .players
        .get(&id)
        .map(|player| *player.uuid.as_bytes())
    else {
        return false;
    };
    let now = region.tick.game_time();
    let mut response = false;
    region.entities.with_mut(entity_id, |entity| {
        if matches!(entity.kind, EntityKind::Decor(_))
            && let Some(data) = entity.decor_mut()
            && let mc_bamboo_blocks::entity::decor::DecorKind::Interaction(interaction) =
                &mut data.kind
        {
            interaction.attack = Some(PlayerAction {
                player: uuid,
                timestamp: now,
            });
            response = interaction.response;
        }
    });
    let payload = serde_json::json!({
        "entity": crate::advancement_triggers::entity_descriptor(region, entity_id),
        "damage": 1.0,
    });
    crate::advancement_triggers::record(region, id, "minecraft:player_hurt_entity", payload);
    response
}
