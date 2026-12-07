//! 队伍规则接进游戏逻辑：友军伤害和死亡消息可见性。
//!
//! Team rules in game logic: friendly fire and death message visibility.

use mc_bamboo_blocks::entity::mob::{DamageKind, DamageSource};
use mc_bamboo_data::packets::play::clientbound;
use mc_bamboo_protocol::packet::play::GameMode;

use crate::world::tests::{Client, Harness, frames_with_id};

fn run(server: &mut Harness, client: &Client, text: &str) {
    if let Some(player) = server.region().players.get_mut(&client.id) {
        player.spam = Default::default();
    }
    server.request(
        client,
        mc_bamboo_protocol::packet::play::PlayRequest::ChatCommand {
            command: text.to_owned(),
            signed: None,
        },
    );
    server.tick();
}

/// 一名管理员和两名生存模式的玩家，`A`、`B` 在 `red` 队，`C` 没有队伍。
///
/// An operator and survival players: `A` and `B` in team `red`, `C` without a team.
fn scene() -> (Harness, Client, Client, Client, Client) {
    let mut server = Harness::new(2);
    let op = server.join_and_settle("Op");
    server
        .region()
        .players
        .get_mut(&op.id)
        .unwrap()
        .permission_level = 2;
    let a = server.join_and_settle("A");
    let b = server.join_and_settle("B");
    let c = server.join_and_settle("C");
    for client in [&a, &b, &c] {
        let player = server.region().players.get_mut(&client.id).unwrap();
        player.game_mode = GameMode::Survival;
        player.health.invulnerable_time = 0;
    }
    for text in ["team add red", "team join red A", "team join red B"] {
        run(&mut server, &op, text);
    }
    (server, op, a, b, c)
}

fn hit(server: &mut Harness, attacker: &Client, victim: &Client) -> bool {
    let mut source = DamageSource::environment(DamageKind::PlayerAttack);
    source.attacker = Some(attacker.id.0);
    source.direct = Some(attacker.id.0);
    source.attacker_is_player = true;
    let region = server.region();
    let player = region.players.get_mut(&victim.id).unwrap();
    player.health.invulnerable_time = 0;
    player.health.health = 20.0;
    player.health.damage_cooldown = 0;
    player.health.last_hurt = 0.0;
    crate::player_hurt::hurt_player(region, victim.id, source, 2.0, &mut None)
}

#[test]
fn friendly_fire_off_protects_teammates_only() {
    let (mut server, op, a, b, c) = scene();
    assert!(hit(&mut server, &a, &b), "friendly fire is on by default");
    run(&mut server, &op, "team modify red friendlyFire false");
    assert!(!hit(&mut server, &a, &b), "teammates are spared");
    assert!(!hit(&mut server, &b, &a));
    assert!(hit(&mut server, &a, &c), "other players are not");
    assert!(hit(&mut server, &c, &a));
    run(&mut server, &op, "team modify red friendlyFire true");
    assert!(hit(&mut server, &a, &b));
}

#[test]
fn pvp_off_blocks_every_player_source() {
    let (mut server, op, a, _b, c) = scene();
    assert!(hit(&mut server, &c, &a));
    run(&mut server, &op, "gamerule pvp false");
    assert!(!hit(&mut server, &c, &a));
}

fn saw_death(client: &Client) -> bool {
    let key = b"death.attack.genericKill";
    frames_with_id(&client.take_frames(), clientbound::SYSTEM_CHAT)
        .iter()
        .any(|frame| frame.body.windows(key.len()).any(|window| window == key))
}

/// 把 `A` 杀掉再复活，返回 `[A, B, C]` 各自有没有在聊天栏看到死亡消息。
///
/// Kill `A` and bring it back; returns whether each of `[A, B, C]` saw the death message
/// in chat.
fn kill_a(server: &mut Harness, op: &Client, clients: [&Client; 3]) -> [bool; 3] {
    for client in clients {
        client.take_frames();
    }
    run(server, op, "kill A");
    let seen = clients.map(saw_death);
    crate::player_respawn::respawn(server.region(), clients[0].id);
    // 重生后客户端再发一次 `player_loaded`，下一轮的 `/kill` 才打得到。
    // The client sends `player_loaded` again after respawning so the next `/kill` lands.
    server.load_player(clients[0]);
    server.tick();
    seen
}

#[test]
fn death_messages_follow_the_team_visibility() {
    let (mut server, op, a, b, c) = scene();
    let clients = [&a, &b, &c];
    assert_eq!(kill_a(&mut server, &op, clients), [true, true, true]);
    run(
        &mut server,
        &op,
        "team modify red deathMessageVisibility hideForOtherTeams",
    );
    assert_eq!(kill_a(&mut server, &op, clients), [false, true, false]);
    run(
        &mut server,
        &op,
        "team modify red deathMessageVisibility hideForOwnTeam",
    );
    assert_eq!(kill_a(&mut server, &op, clients), [false, false, true]);
    run(
        &mut server,
        &op,
        "team modify red deathMessageVisibility never",
    );
    assert_eq!(kill_a(&mut server, &op, clients), [false, false, false]);
    run(
        &mut server,
        &op,
        "team modify red deathMessageVisibility always",
    );
    assert_eq!(kill_a(&mut server, &op, clients), [true, true, true]);
}

#[test]
fn a_victim_without_a_team_is_announced_to_everyone() {
    let (mut server, op, a, b, c) = scene();
    run(
        &mut server,
        &op,
        "team modify red deathMessageVisibility never",
    );
    for client in [&a, &b, &c] {
        client.take_frames();
    }
    run(&mut server, &op, "kill C");
    assert_eq!([&a, &b, &c].map(saw_death), [true, true, true]);
}

/// 让 `attacker` 满充能左键 `victim`，返回 `(victim 掉的血, attacker 收到的音效 ID)`。
///
/// A full-strength left click from `attacker` on `victim`; returns `(health the victim
/// lost, sound ids the attacker received)`.
fn melee(server: &mut Harness, attacker: &Client, victim: &Client) -> (f32, Vec<i32>) {
    let region = server.region();
    let position = region.players[&attacker.id].position();
    let player = region.players.get_mut(&attacker.id).unwrap();
    player.attack_strength_ticker = 100;
    // 上一下的击退可能把受害者推出够距，先放回攻击者脚下。
    // The previous knockback may have pushed the victim out of reach; put it back.
    let victim_player = region.players.get_mut(&victim.id).unwrap();
    victim_player.set_position(&mut region.player_grid, position);
    victim_player.motion.delta = mc_bamboo_core::Vec3::default();
    victim_player.health.invulnerable_time = 0;
    victim_player.health.damage_cooldown = 0;
    victim_player.health.last_hurt = 0.0;
    victim_player.health.health = 20.0;
    attacker.take_frames();
    server.request(
        attacker,
        mc_bamboo_protocol::packet::play::PlayRequest::Attack {
            entity_id: victim.id.0,
        },
    );
    server.tick();
    let lost = 20.0 - server.region().players[&victim.id].health.health;
    (
        lost,
        crate::world::tests::sound_event_ids(&attacker.take_frames()),
    )
}

/// 官方 `Player.attack` 打同队、不许友军伤害的队友时照常出手：`hurtServer` 拒绝，
/// 攻击者只播 `PLAYER_ATTACK_NODAMAGE`，充能照样清零。PVP 关掉时也一样。
///
/// Vanilla `Player.attack` on a teammate without friendly fire still swings through:
/// `hurtServer` refuses, the attacker plays only `PLAYER_ATTACK_NODAMAGE` and the charge
/// still resets. The same holds with PVP off.
#[test]
fn a_refused_melee_hit_plays_the_nodamage_sound() {
    use mc_bamboo_data::sounds::sound_event;
    let nodamage = i32::from(sound_event("minecraft:entity.player.attack.nodamage"));
    let strong = i32::from(sound_event("minecraft:entity.player.attack.strong"));
    let (mut server, op, a, b, c) = scene();
    let (lost, sounds) = melee(&mut server, &a, &b);
    assert!(
        lost > 0.0 && sounds.contains(&strong),
        "friendly fire is on"
    );
    run(&mut server, &op, "team modify red friendlyFire false");
    let (lost, sounds) = melee(&mut server, &a, &b);
    assert_eq!(lost, 0.0, "teammates are spared");
    assert!(sounds.contains(&nodamage) && !sounds.contains(&strong));
    assert!(
        server.region().players[&a.id].attack_strength_ticker < 100,
        "the charge resets"
    );
    run(&mut server, &op, "gamerule pvp false");
    let (lost, sounds) = melee(&mut server, &c, &a);
    assert_eq!(lost, 0.0, "pvp is off");
    assert!(sounds.contains(&nodamage) && !sounds.contains(&strong));
}

/// 死亡消息里玩家的名字是 `Player.getDisplayName()`：队伍前后缀和颜色套在里面，点击、
/// 悬停和 insertion 在外层，键序照官方 `HashMap`。没有队伍的人不变。
///
/// The player name in death messages is `Player.getDisplayName()`: team prefix, suffix
/// and colour inside, click, hover and insertion outside, keys in vanilla `HashMap`
/// order. A player without a team is unchanged.
#[test]
fn death_message_names_carry_the_team_format() {
    use mc_bamboo_nbt::Tag;
    let (mut server, op, a, _b, c) = scene();
    for text in [
        "team modify red color red",
        "team modify red prefix \"[R] \"",
    ] {
        run(&mut server, &op, text);
    }
    let region = server.region();
    let board = &region.global.scoreboard;
    let uuid = *region.players[&a.id].uuid.as_bytes();
    let name = crate::player_death::player_display_name(board, "A", uuid);
    let Tag::Compound(entries) = name.tag() else {
        panic!("a team-formatted name is a compound");
    };
    let keys: Vec<&str> = entries.iter().map(|(key, _)| key.as_str()).collect();
    assert_eq!(
        keys,
        [
            "click_event",
            "color",
            "extra",
            "insertion",
            "text",
            "hover_event"
        ]
    );
    let text = format!("{entries:?}");
    assert!(text.contains("[R] ") && text.contains("\"red\""), "{text}");
    let uuid = *region.players[&c.id].uuid.as_bytes();
    assert_eq!(
        crate::player_death::player_display_name(board, "C", uuid),
        crate::player_death::victim_component("C", uuid)
    );
}
