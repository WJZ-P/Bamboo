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

#[cfg(test)]
mod tests {
    use crate::command::{on_command, tests::world_with};
    use mc_bamboo_blocks::entity::{
        Entity,
        decor::{DecorKind, PlayerAction},
    };
    use mc_bamboo_core::Vec3;
    use mc_bamboo_data::registries::entity_type;
    use mc_bamboo_nbt::Tag;

    /// `/summon` 带 NBT 的文字展示实体，`/data merge` 改文字，标记从不配对。
    ///
    /// A summoned text display with NBT, `/data merge` changes its text, and a
    /// marker never pairs.
    #[test]
    fn summon_and_merge_text_displays_and_markers() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        on_command(
            &mut global,
            &mut region,
            id,
            "summon minecraft:text_display 2.5 -60 2.5 {text:\"Hi\",line_width:80}",
            None,
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "summon minecraft:marker 2.5 -60 2.5 {data:{k:1}}",
            None,
        );
        let mut display = None;
        let mut marker = None;
        for uid in region.entities.ids() {
            match region.entities.public_at(uid).map(|public| &public.kind) {
                Some(mc_bamboo_blocks::entity::KindPublic::Decor(data)) if data.is_marker() => {
                    marker = Some(uid);
                }
                Some(mc_bamboo_blocks::entity::KindPublic::Decor(_)) => display = Some(uid),
                _ => {}
            }
        }
        let (display, marker) = (display.expect("展示实体"), marker.expect("标记"));
        on_command(
            &mut global,
            &mut region,
            id,
            "data merge entity @e[type=text_display,limit=1] {text:\"Bye\"}",
            None,
        );
        let entity = region.entities.get(display).expect("展示实体还在");
        let DecorKind::Text { text, .. } = &entity.decor_data().expect("装饰实体").kind else {
            panic!("文字展示实体");
        };
        assert_eq!(text.text, Tag::String("Bye".to_owned()));
        assert_eq!(text.line_width, 80);
        let saved = mc_bamboo_blocks::archive::write_entity(
            &region.entities.get(marker).expect("标记").split(),
        )
        .expect("存档");
        assert!(
            saved.to_snbt().contains("data:{k:1}"),
            "{}",
            saved.to_snbt()
        );
        crate::entity_tracking::sync(&mut region);
        assert!(region.entity_tracking.seen_by(marker).is_empty());
    }

    #[test]
    fn dynamic_display_text_uses_its_saved_position_and_preserves_the_previous_text_on_error() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        for line in [
            r#"summon marker 2 -60 2 {CustomName:"Near"}"#,
            r#"summon marker 12 -60 2 {CustomName:"Far"}"#,
            "scoreboard objectives add count dummy",
            "scoreboard players set 00000000-0000-0000-0000-000000000031 count 37",
            r#"data merge storage test:display {line:"Stored"}"#,
            "setblock 3 -60 2 chest",
        ] {
            on_command(&mut global, &mut region, id, line, None);
        }
        global.publish(&mut region);
        on_command(
            &mut global,
            &mut region,
            id,
            r#"summon text_display 12 -60 2 {Pos:[2d,-60d,2d],UUID:[I;0,0,0,49],CustomName:"Label",text:{text:"",extra:[{selector:"@e[type=marker,sort=nearest,limit=1]"},{score:{name:"*",objective:"count"}},{nbt:"CustomName",entity:"@s",interpret:1b},{nbt:"line",storage:"test:display",interpret:1b},{nbt:"id",block:"~1 ~ ~",interpret:1b}]}}"#,
            None,
        );
        let uid = region
            .entities
            .iter_public()
            .find(|p| p.kind.entity_type() == entity_type::TEXT_DISPLAY)
            .unwrap()
            .uid;
        let saved = |region: &crate::region::Region| {
            let row = region.entities.get(uid).unwrap().split();
            assert_eq!(row.public.position, Vec3::new(12.5, -60.0, 2.5));
            crate::command::text::display::text(&row).unwrap().clone()
        };
        let resolved = saved(&region);
        let encoded = resolved.to_snbt();
        for expected in ["Near", "37", "Label", "Stored", "minecraft:chest"] {
            assert!(encoded.contains(expected), "{expected}: {encoded}");
        }
        assert!(!encoded.contains("Far"));
        assert!(
            !mc_bamboo_protocol::components::text::checked_display_text(&resolved)
                .unwrap()
                .1
        );
        on_command(
            &mut global,
            &mut region,
            id,
            r#"data modify entity @e[type=text_display,limit=1] text set value {score:{name:"@e[type=marker]",objective:"count"}}"#,
            None,
        );
        assert_eq!(saved(&region), resolved);
    }

    /// 左键 / 右键交互实体记下玩家和时刻，`execute on attacker|target` 找得到这名玩家。
    ///
    /// Clicking an interaction records the player and the time, and
    /// `execute on attacker|target` finds the player.
    #[test]
    fn interactions_remember_the_player() {
        let (mut global, mut region, id) = world_with("Kitten", 2);
        let uid = region.entities.spawn(
            Entity::decor(entity_type::INTERACTION, Vec3::new(1.5, -60.0, 1.5)).expect("类型"),
        );
        let _ = super::record_attack(&mut region, id, uid);
        let _ = super::interact(
            &mut region,
            id,
            uid,
            mc_bamboo_core::Hand::Main,
            false,
            "minecraft:air",
        );
        let uuid = *region.players[&id].uuid.as_bytes();
        let entity = region.entities.get(uid).expect("交互实体");
        let interaction = entity
            .decor_data()
            .and_then(|data| data.interaction())
            .expect("字段");
        assert_eq!(interaction.attack.map(|action| action.player), Some(uuid));
        assert!(
            matches!(interaction.interaction, Some(PlayerAction { player, .. }) if player == uuid)
        );
        on_command(
            &mut global,
            &mut region,
            id,
            "execute as @e[type=interaction] on attacker run tag @s add hit",
            None,
        );
        assert!(region.players[&id].tags.iter().any(|tag| tag == "hit"));
    }

    /// 手工跑的微基准：视野里摆 5000 个没人动的文字展示实体，整刻多花多少。用法：
    /// `cargo test -p mc-bamboo-game --release --lib decor::tests::idle -- --ignored --nocapture`。
    ///
    /// Manual microbenchmark: the extra cost per tick of 5000 idle text displays in view.
    #[test]
    #[ignore = "手工跑的微基准"]
    fn idle_text_displays_cost_per_tick() {
        use std::time::{Duration, Instant};

        fn setup(count: usize) -> crate::world::tests::Harness {
            let mut server = crate::world::tests::Harness::new(8);
            let _client = server.join_and_settle("Viewer");
            let center = server
                .region()
                .players
                .values()
                .next()
                .expect("玩家")
                .position();
            for index in 0..count {
                let x = center.x - 32.0 + (index % 64) as f64;
                let z = center.z - 32.0 + ((index / 64) % 64) as f64;
                let y = center.y + 2.0 + (index / 4096) as f64;
                let mut entity =
                    Entity::decor(entity_type::TEXT_DISPLAY, Vec3::new(x, y, z)).expect("类型");
                if let Some(data) = entity.decor_mut()
                    && let DecorKind::Text { text, .. } = &mut data.kind
                {
                    text.text = Tag::String(format!("Hologram #{index}"));
                }
                server.region().entities.spawn(entity);
            }
            for _ in 0..60 {
                server.tick();
            }
            server
        }

        fn run(server: &mut crate::world::tests::Harness, ticks: u32) -> Duration {
            let start = Instant::now();
            for _ in 0..ticks {
                server.tick();
            }
            start.elapsed() / ticks
        }

        let mut empty = setup(0);
        let mut full = setup(5000);
        // 分段：实体刻和追踪同步各自多少。
        // Breakdown: the entity tick and the tracker sync separately.
        for (label, server) in [("empty", &mut empty), ("5000", &mut full)] {
            let region = server.region();
            let start = Instant::now();
            for _ in 0..200 {
                crate::interaction::run_entity_ticks(0, region, None);
            }
            let ticks = start.elapsed() / 200;
            let start = Instant::now();
            for _ in 0..200 {
                crate::entity_tracking::sync(region);
                region.links.flush();
            }
            let sync = start.elapsed() / 200;
            println!("{label}: entity tick {ticks:?}, tracker sync {sync:?}");
        }
        let seen = full
            .region()
            .entity_tracking
            .pairs()
            .iter()
            .filter(|(_, viewers)| !viewers.is_empty())
            .count();
        let (mut base, mut loaded) = (Duration::MAX, Duration::MAX);
        for _ in 0..5 {
            base = base.min(run(&mut empty, 200));
            loaded = loaded.min(run(&mut full, 200));
        }
        println!(
            "idle text displays: {seen} paired; empty {base:?}/tick, 5000 displays {loaded:?}/tick, extra {:?}",
            loaded.saturating_sub(base)
        );
    }
}
